//! One start of an agent program: its arguments, its environment, its events and its end.

use std::env::{join_paths, split_paths};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::fs::{FileExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use hall_core::integrity::forms;
use hall_core::text::{self, Field};
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::unix::pipe;
use tokio::time::{sleep, timeout};

const OUTPUT_CAP: usize = 8 * 1024 * 1024;
const LINE_CAP: usize = 1024 * 1024;
const ERROR_CAP: usize = 64 * 1024;
const ERROR_SHOWN: usize = 200;
const NOTES: usize = 3;
const POLL: Duration = Duration::from_millis(20);
// A program that left the group can hold an output open.
const DRAIN: Duration = Duration::from_secs(1);

const CLAUDE: &[&str] = &[
    "-p",
    "--restricted",
    "--strict-mcp-config",
    "--permission-mode",
    "dontAsk",
    "--no-session-persistence",
    "--tools",
];
const CODEX: &[&str] = &[
    "exec",
    "-c",
    "web_search=\"disabled\"",
    "-c",
    "agents.enabled=false",
    "-c",
    "project_doc_max_bytes=0",
    "-c",
    "allow_login_shell=false",
    "-c",
    "shell_environment_policy.inherit=\"core\"",
    "-c",
    "shell_environment_policy.ignore_default_excludes=false",
    "--disable",
    "apps",
    "--disable",
    "plugins",
    "--disable",
    "multi_agent",
    "--disable",
    "image_generation",
    "--disable",
    "browser_use",
    "--disable",
    "computer_use",
    "--disable",
    "hooks",
    "-s",
    "read-only",
    "--ephemeral",
    "--ignore-user-config",
    "--skip-git-repo-check",
    "--json",
    "-o",
    "/dev/null",
    "-C",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Program {
    Claude,
    Codex,
}

impl Program {
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    pub fn vendor(self) -> &'static str {
        match self {
            Self::Claude => "Anthropic",
            Self::Codex => "OpenAI",
        }
    }

    /// Look only in absolute folders. The folder of the talk becomes the work folder, so a
    /// relative one can name a program of that folder.
    pub fn find(self, path: Option<&OsStr>) -> Option<PathBuf> {
        folders(path?)
            .map(|folder| folder.join(self.name()))
            .find(|file| {
                fs::metadata(file)
                    .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            })
    }

    pub fn args(self, model: &str, dir: &Path, reads: bool) -> Vec<OsString> {
        let mut args: Vec<OsString> = match self {
            Self::Claude => CLAUDE,
            Self::Codex => CODEX,
        }
        .iter()
        .map(OsString::from)
        .collect();
        match self {
            Self::Claude => {
                let tools = if reads { "Read,Grep,Glob" } else { "" };
                args.extend([tools, "--model", model, "--output-format", "json"].map(Into::into));
            }
            Self::Codex => {
                args.push(dir.into());
                if model != "default" {
                    args.extend(["-m", model].map(Into::into));
                }
                args.push("-".into());
            }
        }
        args
    }

    /// Take only the names that the program needs. A secret of the caller does not reach it.
    pub fn environment(
        self,
        get: impl Fn(&str) -> Option<OsString>,
    ) -> Vec<(&'static str, OsString)> {
        let own: &[&str] = match self {
            Self::Claude => &["CLAUDE_CONFIG_DIR", "ANTHROPIC_API_KEY"],
            Self::Codex => &["CODEX_HOME", "OPENAI_API_KEY"],
        };
        let path = get("PATH")
            .and_then(|path| join_paths(folders(&path)).ok())
            .filter(|path| !path.is_empty());
        let names = [
            "HOME", "USER", "LOGNAME", "SHELL", "LANG", "LC_ALL", "TMPDIR",
        ];
        path.map(|path| ("PATH", path))
            .into_iter()
            .chain(
                names
                    .iter()
                    .chain(own)
                    .filter_map(|&name| Some((name, get(name)?))),
            )
            .collect()
    }
}

fn folders(path: &OsStr) -> impl Iterator<Item = PathBuf> {
    split_paths(path).filter(|folder| folder.is_absolute())
}

/// The name becomes an argument and is printed, so it can be no flag, no key and no word.
pub fn is_model(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/-[]".contains(&b))
        && is_public(name)
}

fn is_public(value: &str) -> bool {
    text::check_secrets([(Field::Answer, value)]).is_ok()
        && forms(&value.to_ascii_lowercase()).next().is_none()
}

#[derive(Clone, Copy)]
pub enum Form {
    Agent(Program),
    Text,
    /// A call whose exit number is the answer. Its output is never a text of an error.
    Exit {
        /// Without this, the outputs of the program go to nothing.
        read: bool,
    },
}

/// A program that the hall found, with its environment.
pub struct Tool {
    pub program: Program,
    pub path: PathBuf,
    pub env: Vec<(&'static str, OsString)>,
}

pub struct Launch<'a> {
    pub tool: &'a Tool,
    pub args: Vec<OsString>,
    pub dir: &'a Path,
    pub card: String,
    pub time: Duration,
    pub form: Form,
}

/// Each of the two ends the program.
#[derive(Clone, Default)]
pub struct Halt {
    pub all: Arc<AtomicBool>,
    pub one: Arc<AtomicBool>,
}

impl Halt {
    fn is_set(&self) -> bool {
        self.all.load(Ordering::Relaxed) || self.one.load(Ordering::Relaxed)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum Failure {
    Halted,
    Time,
    Size,
    Empty,
    /// The type of an event that the hall does not permit. The program wrote it.
    Event(String),
    Program(String),
}

pub struct Report {
    pub result: Result<String, Failure>,
    /// The error items of Codex. Nothing stands for a text that can not be shown.
    pub notes: Vec<Option<String>>,
    /// The last error text of a program with no answer, if no note has it.
    pub error: Option<String>,
    pub fault_report: Option<String>,
    /// The program reported an error, also one that can not be shown.
    pub reported: bool,
    pub tokens: Option<u64>,
    pub price: Option<f64>,
    pub time: Duration,
    /// The exit number of a `Form::Exit` call. Nothing for an end by a signal.
    pub code: Option<i32>,
}

/// Start one program and give its end to `done`. The program and the caller then both hold the
/// lock. The lock file is the error output of the program: a launcher can close each other file
/// before the real program starts, but it hands on this one.
pub fn start(
    launch: Launch<'_>,
    lock: Option<File>,
    halt: Halt,
    done: impl FnOnce(Report) + Send + 'static,
) -> io::Result<Option<File>> {
    let (errors, saved) = match &lock {
        Some(lock) => {
            lock.set_len(0)?;
            (lock.try_clone()?.into(), Some(lock.try_clone()?))
        }
        None => (Stdio::piped(), None),
    };
    let (output, errors) = if matches!(launch.form, Form::Exit { read: false }) {
        (Stdio::null(), Stdio::null())
    } else {
        (Stdio::piped(), errors)
    };
    let mut command = Command::new(&launch.tool.path);
    command
        .args(&launch.args)
        .env_clear()
        .envs(launch.tool.env.iter().map(|(name, value)| (name, value)))
        .current_dir(launch.dir)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(output)
        .stderr(errors);
    let Launch {
        card, time, form, ..
    } = launch;
    // The thread comes first, so no program starts that nobody watches.
    let (send, receive) = mpsc::sync_channel::<Group>(1);
    std::thread::Builder::new().spawn(move || {
        if let Ok(group) = receive.recv() {
            done(watch(group, saved, card, time, &halt, form));
        }
    })?;
    let group = Group {
        child: command.spawn()?,
        reaped: false,
    };
    send.send(group)
        .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
    Ok(lock)
}

/// The program and all that it started, in one process group.
struct Group {
    child: Child,
    reaped: bool,
}

impl Group {
    fn pid(&self) -> Pid {
        Pid::from_child(&self.child)
    }

    /// Before the reap, nobody else can get the number of this group.
    fn kill(&self) {
        // A group with no living program gives an error, and then there is nothing to end.
        let _ = kill_process_group(self.pid(), Signal::KILL);
    }

    fn reap(&mut self) -> io::Result<ExitStatus> {
        self.kill();
        let status = self.child.wait();
        self.reaped = true;
        status
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if !self.reaped {
            drop(self.reap());
        }
    }
}

/// `saved` is the file of the error output, if this is no pipe.
fn watch(
    group: Group,
    saved: Option<File>,
    card: String,
    time: Duration,
    halt: &Halt,
    form: Form,
) -> Report {
    let started = Instant::now();
    let mut reader = Reader::new(form);
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Failure::Program("The hall could not read the program.".into()))
        .and_then(|runtime| {
            runtime.block_on(follow(
                group,
                saved,
                &card,
                started + time,
                halt,
                &mut reader,
            ))
        });
    Report {
        result,
        error: reader.unseen_reason().cloned(),
        fault_report: reader.fault_report,
        reported: reader.reported,
        notes: reader.notes,
        tokens: reader.tokens,
        price: reader.price,
        time: started.elapsed(),
        code: reader.code,
    }
}

async fn follow(
    mut group: Group,
    saved: Option<File>,
    card: &str,
    end: Instant,
    halt: &Halt,
    reader: &mut Reader,
) -> Result<String, Failure> {
    let pid = group.pid();
    let (input, output, errors) = (
        group.child.stdin.take(),
        group.child.stdout.take(),
        group.child.stderr.take(),
    );
    let mut last = Vec::new();
    let read = {
        let mut streams = pin!(async {
            tokio::try_join!(
                feed(input.map(Into::into), card),
                async {
                    let Some(output) = output else {
                        return Ok(());
                    };
                    lines(Some(output.into()), OUTPUT_CAP, |line| reader.line(line)).await
                },
                async {
                    let Some(errors) = errors else {
                        return Ok(());
                    };
                    lines(Some(errors.into()), ERROR_CAP, |line| {
                        if !line.trim_ascii().is_empty() {
                            last = line.to_vec();
                        }
                        Ok(())
                    })
                    .await
                },
            )
        });
        let ended = tokio::select! {
            biased;
            read = &mut streams => match read {
                Ok(_) => exit(pid, end, halt, saved.as_ref()).await.map(|()| true),
                Err(failure) => Err(failure),
            },
            ended = exit(pid, end, halt, saved.as_ref()) => ended.map(|()| false),
        };
        // The program ended or must end. Then no program that it left can go on.
        group.kill();
        match ended {
            Ok(false) => match timeout(DRAIN, streams).await {
                Ok(read) => read.map(drop),
                Err(_) => Ok(()),
            },
            other => other.map(drop),
        }
    };
    let status = group
        .reap()
        .map_err(|_| Failure::Program("The hall lost the program.".into()));
    let errors = saved.map_or(Ok(last), |file| take_errors(&file));
    read?;
    reader.finish(status?, &errors?)
}

/// Read the last line of the error output and leave the file empty.
fn take_errors(file: &File) -> Result<Vec<u8>, Failure> {
    let broken = |_| Failure::Program("The hall could not read the program.".into());
    let size = file.metadata().map_err(broken)?.len();
    let size = usize::try_from(size).map_err(|_| Failure::Size)?;
    let mut text = vec![0; size.min(ERROR_CAP)];
    let read = file.read_exact_at(&mut text, 0);
    file.set_len(0).and(read).map_err(broken)?;
    if size > ERROR_CAP {
        return Err(Failure::Size);
    }
    let last = text
        .split(|&byte| byte == b'\n')
        .rfind(|line| !line.trim_ascii().is_empty());
    Ok(last.unwrap_or_default().to_vec())
}

/// Wait for the end of the program and leave it unreaped.
async fn exit(pid: Pid, end: Instant, halt: &Halt, errors: Option<&File>) -> Result<(), Failure> {
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
    while Instant::now() < end {
        if halt.is_set() {
            return Err(Failure::Halted);
        }
        if !matches!(waitid(WaitId::Pid(pid), options), Ok(None)) {
            return Ok(());
        }
        // A pipe has its own limit. A file has none.
        if errors
            .and_then(|file| file.metadata().ok())
            .is_some_and(|meta| meta.len() > ERROR_CAP as u64)
        {
            return Err(Failure::Size);
        }
        sleep(POLL).await;
    }
    Err(Failure::Time)
}

async fn feed(input: Option<OwnedFd>, card: &str) -> Result<(), Failure> {
    let mut input = input
        .and_then(|input| pipe::Sender::from_owned_fd(input).ok())
        .ok_or_else(|| Failure::Program("The hall could not send the card.".into()))?;
    // A program can end before it reads all. Its answer or its exit then says enough.
    drop(input.write_all(card.as_bytes()).await);
    Ok(())
}

async fn lines(
    output: Option<OwnedFd>,
    cap: usize,
    mut each: impl FnMut(&[u8]) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let broken = || Failure::Program("The hall could not read the program.".into());
    let mut output = output
        .and_then(|output| pipe::Receiver::from_owned_fd(output).ok())
        .ok_or_else(broken)?;
    let mut chunk = [0; 8192];
    let mut line = Vec::new();
    let mut total = 0;
    while total <= cap {
        let n = output.read(&mut chunk).await.map_err(|_| broken())?;
        if n == 0 {
            return if line.is_empty() { Ok(()) } else { each(&line) };
        }
        total += n;
        for part in chunk[..n].split_inclusive(|&b| b == b'\n') {
            let (text, whole) = match part.strip_suffix(b"\n") {
                Some(text) => (text, true),
                None => (part, false),
            };
            if line.len() + text.len() > LINE_CAP {
                return Err(Failure::Size);
            }
            line.extend_from_slice(text);
            if whole {
                each(&line)?;
                line.clear();
            }
        }
    }
    Err(Failure::Size)
}

struct Reader {
    form: Form,
    text: String,
    answer: Option<String>,
    done: bool,
    /// The last error text that the program gave and that can be shown.
    error: Option<String>,
    fault_report: Option<String>,
    reported: bool,
    notes: Vec<Option<String>>,
    tokens: Option<u64>,
    price: Option<f64>,
    code: Option<i32>,
}

impl Reader {
    fn new(form: Form) -> Self {
        Self {
            form,
            text: String::new(),
            answer: None,
            done: false,
            error: None,
            fault_report: None,
            reported: false,
            notes: Vec::new(),
            tokens: None,
            price: None,
            code: None,
        }
    }

    fn line(&mut self, line: &[u8]) -> Result<(), Failure> {
        if matches!(self.form, Form::Agent(Program::Codex)) {
            return self.event(line);
        }
        self.text.push_str(&String::from_utf8_lossy(line));
        self.text.push('\n');
        Ok(())
    }

    /// Read one event of Codex. Only a tool that the hall knows can pass.
    fn event(&mut self, line: &[u8]) -> Result<(), Failure> {
        let other = |name: &str| Err(Failure::Event(name.to_owned()));
        let Ok(Value::Object(event)) = serde_json::from_slice(line) else {
            return other("no JSON object");
        };
        let name = |value: Option<&Value>| {
            value
                .and_then(Value::as_str)
                .unwrap_or("no type")
                .to_owned()
        };
        let kind = name(event.get("type"));
        match kind.as_str() {
            "thread.started" | "turn.started" => (),
            "turn.completed" => {
                self.done = true;
                self.tokens = tokens(event.get("usage"), &["input_tokens", "output_tokens"]);
            }
            // Codex can repair this error itself. Only a failed turn is the end.
            "error" => self.set_error(event.get("message")),
            "turn.failed" => {
                self.set_error(event.get("error").and_then(|error| error.get("message")));
                return Err(Failure::Program(match self.reason() {
                    Some(text) => {
                        let reason = format!("The program reported an error: {text}");
                        self.fault_report = Some(text.clone());
                        reason
                    }
                    None => "The program reported an error.".into(),
                }));
            }
            "item.started" | "item.updated" | "item.completed" => {
                let item = event.get("item");
                let field = |key| item.and_then(|item| item.get(key));
                let item_kind = name(field("type"));
                match item_kind.as_str() {
                    "agent_message" if kind == "item.completed" => {
                        self.answer = field("text").and_then(Value::as_str).map(str::to_owned);
                    }
                    "error" if kind == "item.completed" => {
                        self.reported = true;
                        if self.notes.len() < NOTES {
                            self.notes.push(shown(field("message")));
                        }
                    }
                    // These use no tool. Nobody sees a thought or a list.
                    "reasoning" | "todo_list" | "error" => (),
                    "agent_message" | "command_execution" => (),
                    "tool_call" => {
                        let tool = name(field("tool"));
                        if tool != "exec" {
                            return other(&tool);
                        }
                    }
                    _ => return other(&item_kind),
                }
            }
            _ => return other(&kind),
        }
        Ok(())
    }

    fn set_error(&mut self, text: Option<&Value>) {
        self.reported = true;
        if let Some(text) = shown(text) {
            self.error = Some(text);
        }
    }

    /// The error text of a program that gave no answer.
    fn reason(&self) -> Option<&String> {
        self.error
            .as_ref()
            .or_else(|| self.notes.iter().flatten().last())
            .filter(|_| self.answer.is_none())
    }

    /// The reason, if no note shows the same text.
    fn unseen_reason(&self) -> Option<&String> {
        self.reason()
            .filter(|&text| !self.notes.iter().flatten().any(|note| note == text))
    }

    fn finish(&mut self, status: ExitStatus, last: &[u8]) -> Result<String, Failure> {
        match self.form {
            Form::Agent(Program::Codex) => (),
            Form::Agent(Program::Claude) => self.result(),
            Form::Text => {
                self.done = status.success();
                self.answer = self.done.then(|| std::mem::take(&mut self.text));
            }
            Form::Exit { .. } => {
                self.code = status.code();
                return Ok(std::mem::take(&mut self.text));
            }
        }
        if !self.done || !status.success() {
            let how = status.code().map_or_else(
                || "The program ended by a signal.".into(),
                |code| format!("The program ended with exit {code} and no full answer."),
            );
            if let Some(text) = self.reason() {
                let reason = format!("{how} It reported: {text}");
                self.fault_report = Some(text.clone());
                return Err(Failure::Program(reason));
            }
            let line = if self.answer.is_none() {
                last_error(last)
            } else {
                None
            };
            return Err(Failure::Program(match line {
                Some(line) => {
                    let reason = format!("{how} Its last error line: {line}");
                    self.fault_report = Some(line);
                    reason
                }
                None => how,
            }));
        }
        self.answer
            .take()
            .filter(|answer| !answer.trim().is_empty())
            .ok_or(Failure::Empty)
    }

    fn result(&mut self) {
        let Ok(Value::Object(result)) = serde_json::from_str(&self.text) else {
            return;
        };
        self.tokens = tokens(
            result.get("usage"),
            &[
                "input_tokens",
                "cache_creation_input_tokens",
                "cache_read_input_tokens",
                "output_tokens",
            ],
        );
        self.price = result
            .get("total_cost_usd")
            .and_then(Value::as_f64)
            .filter(|price| *price >= 0.0);
        let is = |key: &str, value: Value| result.get(key) == Some(&value);
        if is("type", "result".into()) && is("is_error", true.into()) {
            self.set_error(result.get("result"));
        }
        if is("type", "result".into())
            && is("subtype", "success".into())
            && is("is_error", false.into())
            && let Some(Value::String(text)) = result.get("result")
        {
            self.done = true;
            self.answer = Some(text.clone());
        }
    }
}

fn tokens(usage: Option<&Value>, keys: &[&str]) -> Option<u64> {
    let usage = usage?;
    let counts: Vec<u64> = keys
        .iter()
        .filter_map(|key| usage.get(key)?.as_u64())
        .collect();
    (!counts.is_empty()).then(|| counts.into_iter().fold(0, u64::saturating_add))
}

fn last_error(line: &[u8]) -> Option<String> {
    short(&String::from_utf8_lossy(line))
}

fn shown(text: Option<&Value>) -> Option<String> {
    short(text?.as_str()?)
}

/// Make a text of the program safe for the screen, or show nothing of it.
fn short(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || !is_public(text) {
        return None;
    }
    let start: String = text.chars().take(ERROR_SHOWN).collect();
    Some(text::escape(&start))
}

#[cfg(test)]
mod tests;
