//! Before the first start: is each program there and signed in, and what can pay for it?

use std::ffi::OsString;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use serde_json::Value;

use crate::host::Home;
use crate::run::files::Work;
use crate::run::{END_TIME, Step, offline, tool};
use crate::seat::{self, Form, Halt, Launch, Program, Tool};
use crate::wire::Response;

const CALL_TIME: Duration = Duration::from_secs(5);
/// Each start needs `--restricted`, which an older Claude Code does not have.
const OLDEST: [u32; 3] = [2, 1, 248];
/// An older `auth status` could sign a person out.
const STATUS_SAFE: [u32; 3] = [2, 1, 301];

/// What can pay for the starts of one program.
pub struct Pays {
    pub program: Program,
    pub line: &'static str,
    /// The words for the first line of a person, in place of the line.
    pub words: Option<&'static str>,
}

/// A program that can start, or the line with its repair.
type Found = Result<Pays, String>;

/// What the hall can do if the command names no program and Claude Code is not ready.
#[derive(Clone, Copy)]
pub(super) enum Instead {
    /// Codex takes its place.
    Take,
    /// The refusal names the way to choose Codex.
    Name,
}

/// Check each program that the talk starts. If Codex takes the place of Claude Code, the second
/// value is the repair of Claude Code. An error ends `ask` before it opens a talk.
pub(super) fn ready(
    home: &Home,
    models: &mut Vec<(Program, String, u16)>,
    instead: Option<Instead>,
    person: bool,
    stop: &Arc<AtomicBool>,
    show: &mut dyn FnMut(&str),
) -> Step<(Vec<Pays>, Option<String>)> {
    let mut programs: Vec<_> = models.iter().map(|&(program, ..)| program).collect();
    programs.dedup();
    let mut found = check_all(home, &programs, person, stop, show)?;
    let claude_repair = found
        .iter()
        .find_map(|program| program.as_ref().err())
        .filter(|_| matches!(instead, Some(Instead::Take)))
        .cloned();
    if claude_repair.is_some() {
        let codex = check_all(home, &[Program::Codex], person, stop, show)?;
        if codex.iter().all(Result::is_ok) {
            let seats = models.iter().map(|(.., n)| n).sum();
            *models = vec![(Program::Codex, "default".into(), seats)];
            found = codex;
        } else {
            found.extend(codex);
        }
    }
    let mut pays = Vec::new();
    let mut repairs = String::new();
    for program in found {
        match program {
            Ok(ready) => pays.push(ready),
            Err(repair) => {
                repairs.push('\n');
                repairs.push_str(&repair);
            }
        }
    }
    if repairs.is_empty() {
        return Ok((pays, claude_repair));
    }
    if matches!(instead, Some(Instead::Name)) {
        let seats: u16 = models.iter().map(|(.., n)| n).sum();
        repairs.push_str(&format!(
            "\nOr, to use Codex, add --codex default={seats} to the same command. \
             Codex agents can read the files on this computer."
        ));
    }
    let (head, one) = if claude_repair.is_some() {
        ("No agent program is ready.", "You need only one of them. ")
    } else {
        ("An agent program of this command is not ready.", "")
    };
    let text = if person {
        format!("{head} Nothing started.{repairs}\n{one}Then run the same command again.")
    } else {
        format!("{head} No talk opened.{repairs}")
    };
    Err(Response::text(2, text))
}

/// Name each program, then check them at the same time.
fn check_all(
    home: &Home,
    programs: &[Program],
    person: bool,
    stop: &Arc<AtomicBool>,
    show: &mut dyn FnMut(&str),
) -> Step<Vec<Found>> {
    for program in programs {
        show(&format!("Checking {}.", program.name()));
    }
    let found = thread::scope(|scope| {
        let checks: Vec<_> = programs
            .iter()
            .map(|&program| scope.spawn(move || check(home, program, stop)))
            .collect();
        checks
            .into_iter()
            .map(|check| {
                check.join().unwrap_or_else(|_| {
                    Err(Response::text(
                        5,
                        "The hall could not check the agent programs. No talk opened.",
                    ))
                })
            })
            .collect()
    });
    if stop.load(Ordering::Relaxed) {
        let text = if person {
            "Stopped. Nothing started."
        } else {
            "Stopped. No talk opened."
        };
        return Err(Response::text(1, text));
    }
    found
}

fn check(home: &Home, program: Program, stop: &Arc<AtomicBool>) -> Step<Found> {
    let Some(tool) = tool(program) else {
        let package = match program {
            Program::Claude => "@anthropic-ai/claude-code",
            Program::Codex => "@openai/codex",
        };
        return Ok(Err(format!(
            "{}: not found in PATH. Install it: npm install -g {package}",
            program.name()
        )));
    };
    match program {
        Program::Claude => claude(home, &tool, stop),
        Program::Codex => codex(home, &tool, stop),
    }
}

fn claude(home: &Home, tool: &Tool, stop: &Arc<AtomicBool>) -> Step<Found> {
    let version = call(home, tool, &["--version"], true, stop)?
        .filter(|(code, _)| *code == 0)
        .and_then(|(_, text)| version(&text));
    if let Some(found @ [major, minor, patch]) = version
        && found < OLDEST
    {
        let [a, b, c] = OLDEST;
        return Ok(Err(format!(
            "claude: {major}.{minor}.{patch} is too old. The hall needs {a}.{b}.{c}. Run: claude update"
        )));
    }
    let status = if version.is_some_and(|version| version >= STATUS_SAFE) {
        call(home, tool, &["auth", "status"], true, stop)?
            .and_then(|(code, text)| status(code, &text))
    } else {
        None
    };
    if matches!(status, Some((false, _))) {
        return Ok(Err("claude: not signed in. Run: claude auth login".into()));
    }
    let (line, words) = if has(tool, "ANTHROPIC_API_KEY") {
        (
            "ANTHROPIC_API_KEY is set. This key can pay for each start, also if you have a plan.",
            None,
        )
    } else {
        match status.as_ref().map(|(_, method)| method.as_deref()) {
            Some(Some("api_key")) => (
                "Your API key can pay for each start.",
                Some("on your API key"),
            ),
            Some(Some("claude.ai")) => (
                "These starts can count against your Claude plan.",
                Some("on your Claude plan"),
            ),
            Some(_) => (
                "Your Claude plan or an API key can pay for these starts.",
                Some("on your Claude plan or API key"),
            ),
            None => (
                "The sign-in of claude is not known. The starts can fail, or cost money on your plan or key.",
                None,
            ),
        }
    };
    Ok(Ok(Pays {
        program: Program::Claude,
        line,
        words,
    }))
}

fn codex(home: &Home, tool: &Tool, stop: &Arc<AtomicBool>) -> Step<Found> {
    let code = call(home, tool, &["login", "status"], false, stop)?.map(|(code, _)| code);
    if code == Some(1) {
        return Ok(Err("codex: not signed in. Run: codex login".into()));
    }
    let (line, words) = if has(tool, "OPENAI_API_KEY") {
        (
            "OPENAI_API_KEY is set. This key can pay for each Codex start.",
            None,
        )
    } else if code == Some(0) {
        (
            "Codex starts can count against your ChatGPT plan or your API key.",
            Some("on your ChatGPT plan or API key"),
        )
    } else {
        (
            "The sign-in of codex is not known. The starts can fail, or cost money on your plan or key.",
            None,
        )
    };
    Ok(Ok(Pays {
        program: Program::Codex,
        line,
        words,
    }))
}

/// Call a program in its own empty folder. This starts no model, so it counts as no start.
/// Nothing if the program did not give an exit number in time.
fn call(
    home: &Home,
    tool: &Tool,
    args: &[&str],
    read: bool,
    stop: &Arc<AtomicBool>,
) -> Step<Option<(i32, String)>> {
    if stop.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let work = Work::empty(home).map_err(offline)?;
    let launch = Launch {
        tool,
        args: args.iter().map(OsString::from).collect(),
        dir: &work.path,
        card: String::new(),
        time: CALL_TIME,
        form: Form::Exit { read },
    };
    let halt = Halt {
        all: stop.clone(),
        ..Halt::default()
    };
    let (send, receive) = mpsc::channel();
    let started = seat::start(launch, None, halt, move |report| {
        drop(send.send(report));
    });
    Ok(started
        .ok()
        .and_then(|_| receive.recv_timeout(CALL_TIME + END_TIME).ok())
        .and_then(|report| Some((report.code?, report.result.ok()?))))
}

fn has(tool: &Tool, name: &str) -> bool {
    tool.env
        .iter()
        .any(|(own, value)| *own == name && !value.is_empty())
}

/// Read only the form of the maker.
fn version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.trim().strip_suffix(" (Claude Code)")?.split('.');
    let mut part = || {
        parts
            .next()
            .filter(|part| part.bytes().all(|b| b.is_ascii_digit()))?
            .parse()
            .ok()
    };
    let version = [part()?, part()?, part()?];
    parts.next().is_none().then_some(version)
}

/// Whether the person is signed in, and how. Nothing else of the answer is read.
fn status(code: i32, text: &str) -> Option<(bool, Option<String>)> {
    if !matches!(code, 0 | 1) {
        return None;
    }
    let status: Value = serde_json::from_str(text).ok()?;
    let logged_in = status.get("loggedIn")?.as_bool()?;
    let method = status.get("authMethod").and_then(Value::as_str);
    Some((logged_in, method.map(str::to_owned)))
}
