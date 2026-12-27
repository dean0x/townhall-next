//! The limits of a run, one scratch hall, and one start of an agent program.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, sleep};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use serde_json::Value;
use tokio::signal::unix::{SignalKind, signal};

use crate::support::{Home, Process, text};

pub const STARTS: &str = "HALL_MODEL_STARTS";
pub const OUT: &str = "HALL_MODEL_OUT";
pub const TICK: Duration = Duration::from_millis(50);
const OUTPUT_CAP: u64 = 64 * 1024 * 1024;
const NAMES: [&str; 11] = [
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LC_ALL",
    "TMPDIR",
    "CLAUDE_CONFIG_DIR",
    "ANTHROPIC_API_KEY",
    "CODEX_HOME",
    "OPENAI_API_KEY",
];

/// A reason to end the run. The test shows it as its last line.
pub type Run<T> = Result<T, String>;

/// The permitted number of starts, and the folder for the raw output. One folder serves one
/// run, so a second run can not add its starts to the first one.
pub struct Permit {
    pub cap: u64,
    pub out: PathBuf,
    used: u64,
    file: File,
}

impl Permit {
    /// Check all that the owner gave. `plan` is the most that this test can ever start, and
    /// `least` is the smallest number that is of use.
    pub fn new(name: &str, plan: u64, least: u64, programs: &[&str]) -> Run<Self> {
        let asked = std::env::var(STARTS)
            .ok()
            .and_then(|n| n.parse::<u64>().ok())
            .filter(|&n| n > 0)
            .ok_or_else(|| {
                format!("Nothing started. Set {STARTS} to the number of permitted starts.")
            })?;
        let cap = asked.min(plan);
        println!("{name}: cap of starts {cap}.");
        if cap < least {
            return Err(format!(
                "Nothing started. {name} needs at least {least} starts."
            ));
        }
        let out = folder()?;
        for program in programs {
            println!("{program}: {}", find(program)?.display());
        }
        watch_signals()?;
        Self::open(cap, out)
    }

    /// Begin the count of one run.
    pub fn open(cap: u64, out: PathBuf) -> Run<Self> {
        let file = private(&out.join("starts")).map_err(|_| {
            format!("Nothing started. The folder of {OUT} already has a run. Give a new folder.")
        })?;
        Ok(Self {
            cap,
            out,
            used: 0,
            file,
        })
    }

    /// Count starts before they happen.
    pub fn take(&mut self, n: u64) -> Run<()> {
        if n > self.cap - self.used {
            return Err(format!("The cap of {} starts is reached.", self.cap));
        }
        self.used += n;
        (0..n)
            .try_for_each(|_| self.file.write_all(b"."))
            .and_then(|()| self.file.sync_all())
            .map_err(|error| format!("The start could not be counted: {error}"))
    }

    pub fn used(&self) -> u64 {
        self.used
    }
}

fn folder() -> Run<PathBuf> {
    let wrong = |what: &str| format!("Nothing started. {OUT} {what}");
    let given = std::env::var_os(OUT)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| wrong("must name a folder with its full path."))?;
    let path = fs::canonicalize(given).map_err(|_| wrong("must name a folder that exists."))?;
    let meta = fs::metadata(&path).map_err(|_| wrong("must name a folder that exists."))?;
    if !meta.is_dir() || meta.permissions().mode() & 0o777 != 0o700 {
        return Err(wrong("must name a folder with mode 0700."));
    }
    let repo = fs::canonicalize(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).unwrap();
    if path.starts_with(repo) {
        return Err(wrong("must name a folder outside the repo."));
    }
    Ok(path)
}

/// Find a program as the hall does: only in absolute folders of PATH.
pub fn find(program: &str) -> Run<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(program))
        .find(|file| {
            fs::metadata(file)
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
        .ok_or_else(|| format!("Nothing started. {program} is in no absolute folder of PATH."))
}

/// Make a new file that only the owner can read.
pub fn private(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .append(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

static STOP: AtomicBool = AtomicBool::new(false);

/// Without this, Ctrl-C ends the test at once and its agents go on.
fn watch_signals() -> Run<()> {
    let failed = |error: std::io::Error| format!("Nothing started. No watch for a stop: {error}");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(failed)?;
    let signals = {
        let _guard = runtime.enter();
        [
            SignalKind::interrupt(),
            SignalKind::terminate(),
            SignalKind::hangup(),
        ]
        .map(signal)
    };
    let [interrupt, terminate, hangup] = signals;
    let (mut interrupt, mut terminate, mut hangup) = (
        interrupt.map_err(failed)?,
        terminate.map_err(failed)?,
        hangup.map_err(failed)?,
    );
    thread::spawn(move || {
        runtime.block_on(async {
            tokio::select! {
                _ = interrupt.recv() => (),
                _ = terminate.recv() => (),
                _ = hangup.recv() => (),
            }
        });
        STOP.store(true, Ordering::Relaxed);
    });
    Ok(())
}

pub fn go_on() -> Run<()> {
    if STOP.load(Ordering::Relaxed) {
        return Err("Stopped from outside.".into());
    }
    Ok(())
}

/// The clock of the log.
pub fn now() -> i64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    i64::try_from(time.as_millis()).unwrap()
}

pub struct Talk {
    pub id: String,
    pub lead: String,
    pub words: Vec<String>,
}

/// One scratch hall. Its home, its process and its talks end with the test.
pub struct Stage {
    _server: Process,
    pub home: Home,
    bin: tempfile::TempDir,
}

impl Stage {
    pub fn new() -> Self {
        let home = Home::new();
        // The process makes its own session, and thus its own group.
        let server = home.serve();
        // Only hall is in this folder, so an agent finds no other program of the build.
        let bin = tempfile::tempdir().unwrap();
        symlink(env!("CARGO_BIN_EXE_hall"), bin.path().join("hall")).unwrap();
        Self {
            _server: server,
            home,
            bin,
        }
    }

    /// This folder comes first in the PATH of each program of the test.
    #[cfg(target_os = "macos")]
    pub fn first_folder(&self) -> &Path {
        self.bin.path()
    }

    pub fn open(&self, question: &str, options: [&str; 2], seats: usize, stay: bool) -> Talk {
        let seats = seats.to_string();
        let mut args = vec!["open", "decision", question, "--seats", &seats, "--json"];
        for option in options {
            args.extend(["--option", option]);
        }
        if stay {
            args.push("--stay");
        }
        let data = self.json(&args)["data"].take();
        let string = |value: &Value| value.as_str().unwrap().to_owned();
        Talk {
            id: string(&data["talk"]),
            lead: string(&data["lead"]),
            words: data["seats"]
                .as_array()
                .unwrap()
                .iter()
                .map(|seat| string(&seat["word"]))
                .collect(),
        }
    }

    pub fn json(&self, args: &[&str]) -> Value {
        let out = self.home.run(args);
        let shown = if out.status.success() {
            out.stdout
        } else {
            out.stderr
        };
        serde_json::from_slice(&shown).unwrap_or_else(|error| panic!("{}: {error}", args[0]))
    }

    /// The whole answer of a command that anybody can run.
    pub fn view(&self, args: &[&str]) -> String {
        let out = self.home.run(args);
        format!("{}{}", text(&out.stdout), text(&out.stderr))
    }

    /// Give a program the login of the user and this hall. Marks and keys of the caller stay out.
    pub fn environment(&self, command: &mut Command) {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let folders = std::iter::once(self.bin.path().to_path_buf())
            .chain(std::env::split_paths(&path).filter(|folder| folder.is_absolute()));
        let given: Vec<(&str, OsString)> = NAMES
            .iter()
            .filter_map(|&name| Some((name, std::env::var_os(name)?)))
            .collect();
        command
            .env_clear()
            .envs(given)
            .env("PATH", std::env::join_paths(folders).unwrap())
            .env("HALL_HOME", &self.home.path);
    }

    /// Keep the log of the hall with the raw output, and open this copy.
    pub fn keep_log(&self, permit: &Permit, name: &str) -> rusqlite::Connection {
        let copy = permit.out.join(format!("{name}.db"));
        for suffix in ["", "-wal"] {
            let from = self.home.path.join(format!("hall.db{suffix}"));
            if suffix.is_empty() || from.exists() {
                let mut to = private(&permit.out.join(format!("{name}.db{suffix}"))).unwrap();
                std::io::copy(&mut File::open(from).unwrap(), &mut to).unwrap();
            }
        }
        rusqlite::Connection::open(copy).unwrap()
    }
}

/// One agent program in its own group and its own empty folder.
pub struct Agent {
    pub name: String,
    /// Each output line with the time at which the test saw it.
    pub lines: Vec<(i64, String)>,
    pub time: Duration,
    pub end: String,
    child: Child,
    status: Option<ExitStatus>,
    reader: File,
    rest: Vec<u8>,
    size: u64,
    began: Instant,
    limit: Duration,
    folder: tempfile::TempDir,
}

impl Agent {
    pub fn start(
        permit: &mut Permit,
        stage: &Stage,
        (program, args): (&Path, &[&str]),
        prompt: &str,
        name: &str,
        limit: Duration,
    ) -> Run<Self> {
        let folder = tempfile::tempdir().unwrap();
        fs::set_permissions(folder.path(), PermissionsExt::from_mode(0o700)).unwrap();
        let mut card = tempfile::tempfile().unwrap();
        card.write_all(prompt.as_bytes()).unwrap();
        card.rewind().unwrap();
        let path = permit.out.join(format!("{name}.jsonl"));
        let output = private(&path).unwrap();
        let reader = File::open(&path).unwrap();
        let mut command = Command::new(program);
        stage.environment(&mut command);
        command
            .args(args)
            .current_dir(folder.path())
            .process_group(0)
            .stdin(card)
            .stdout(output.try_clone().unwrap())
            .stderr(output);
        go_on()?;
        permit.take(1)?;
        let child = command
            .spawn()
            .map_err(|error| format!("The program did not start: {error}"))?;
        Ok(Self {
            name: name.into(),
            lines: Vec::new(),
            time: Duration::ZERO,
            end: String::new(),
            child,
            status: None,
            reader,
            rest: Vec::new(),
            size: 0,
            began: Instant::now(),
            limit,
            folder,
        })
    }

    /// Whether this file is in the folder of the agent.
    pub fn has_file(&self, name: &str) -> bool {
        self.folder.path().join(name).exists()
    }

    pub fn has_ended(&self) -> bool {
        self.status.is_some()
    }

    /// Read what is new. Return true when the agent ended.
    pub fn poll(&mut self) -> bool {
        if self.status.is_some() {
            return true;
        }
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
        let ended = !matches!(waitid(WaitId::Pid(self.pid()), options), Ok(None));
        self.read();
        let halt = if self.began.elapsed() > self.limit {
            Some("time limit of the test")
        } else if self.size > OUTPUT_CAP {
            Some("too much output")
        } else {
            None
        };
        if ended {
            self.stop(None);
        } else if halt.is_some() {
            self.stop(halt);
        }
        self.status.is_some()
    }

    /// End the agent and read the rest of its output. The reason is only for one that lives.
    fn stop(&mut self, reason: Option<&str>) {
        let status = self.finish();
        self.read();
        // The last line can have no end.
        let rest = std::mem::take(&mut self.rest);
        self.lines
            .push((now(), String::from_utf8_lossy(&rest).into_owned()));
        self.time = self.began.elapsed();
        self.end = match (reason, status.code()) {
            (Some(reason), _) => reason.into(),
            (None, Some(code)) => format!("exit {code}"),
            (None, None) => format!("signal {}", status.signal().unwrap_or_default()),
        };
    }

    fn read(&mut self) {
        let mut new = Vec::new();
        self.reader.read_to_end(&mut new).unwrap();
        self.size += new.len() as u64;
        self.rest.extend(new);
        let at = now();
        while let Some(end) = self.rest.iter().position(|&byte| byte == b'\n') {
            let line: Vec<_> = self.rest.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line).trim_end().to_owned();
            self.lines.push((at, line));
        }
    }

    fn pid(&self) -> Pid {
        Pid::from_child(&self.child)
    }

    /// End the group before the reap. After it, the number can belong to another program.
    fn finish(&mut self) -> ExitStatus {
        let _ = kill_process_group(self.pid(), Signal::KILL);
        let status = self.child.wait().unwrap();
        self.status = Some(status);
        status
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        if self.status.is_none() {
            self.finish();
        }
    }
}

/// Wait for all agents. `each` runs in each round. A stop ends them, and their numbers stay.
pub fn wait_all(agents: &mut [Agent], mut each: impl FnMut(&[Agent])) -> Run<()> {
    loop {
        each(agents);
        // Each agent has a time limit, so this ends.
        let mut living: Vec<_> = agents
            .iter_mut()
            .filter_map(|agent| (!agent.poll()).then_some(agent))
            .collect();
        if living.is_empty() {
            return Ok(());
        }
        if let Err(stop) = go_on() {
            for agent in &mut living {
                agent.stop(Some("ended by a stop"));
            }
            return Err(stop);
        }
        sleep(TICK);
    }
}

/// Take each word and each code of a talk out of a line for the terminal.
pub fn hide(line: &str, talk: &str) -> String {
    let secret = format!("{talk}-");
    line.split(' ')
        .map(|word| {
            if word.contains(&secret) {
                "[hidden]"
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
