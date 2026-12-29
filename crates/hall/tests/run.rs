//! The runner with a stand-in for claude and codex. No real agent program starts here.
#![cfg(test)]

mod support;

use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader, Seek, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
#[cfg(debug_assertions)]
use std::os::unix::net::UnixDatagram;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
#[cfg(debug_assertions)]
use std::process::Stdio;
use std::process::{Command, Output};
use std::time::Duration;
#[cfg(debug_assertions)]
use std::time::Instant;

use rustix::process::{
    Pid, Resource, Signal, getpgid, getrlimit, kill_process, kill_process_group, test_kill_process,
};
use serde_json::{Value, json};
use support::{Home, Process, Runner, text, wait_until};

const QUESTION: &str = "Where is the key? --model evil $(touch marker) `id`";
const SEAT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/seat.sh");

const LAUNCHER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/launcher.sh");
const FEW_FILES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/few-files.sh");

/// One open talk, a process and a folder with the stand-ins.
struct Play {
    home: Home,
    server: Process,
    dir: PathBuf,
    talk: String,
    lead: String,
    words: Vec<String>,
}

impl Play {
    fn new(seats: u16) -> Self {
        Self::open(seats, &[])
    }

    /// Open a decision with more arguments, as `--ruling`.
    fn open(seats: u16, more: &[&str]) -> Self {
        let options = ["--option", "In the box.", "--option", "On the hook."];
        Self::of("decision", seats, &[&options[..], more].concat())
    }

    /// Open a talk of this format.
    fn of(format: &str, seats: u16, more: &[&str]) -> Self {
        let home = Home::new();
        let server = home.serve();
        let dir = home.dir();
        home.stand_in(SEAT);
        let seats = seats.to_string();
        let args = ["open", format, QUESTION, "--seats", &seats, "--json"];
        let opened = home.run(&[&args[..], more].concat());
        let opened: Value = serde_json::from_slice(&opened.stdout).unwrap();
        let data = &opened["data"];
        let string = |value: &Value| value.as_str().unwrap().to_owned();
        let play = Self {
            talk: string(&data["talk"]),
            lead: string(&data["lead"]),
            words: data["seats"]
                .as_array()
                .unwrap()
                .iter()
                .map(|seat| string(&seat["word"]))
                .collect(),
            home,
            server,
            dir,
        };
        play.version("codex-cli 0.178.0");
        play
    }

    /// Put a launcher before codex, as its real package does.
    fn launcher(&self, as_child: bool) {
        let real = self.dir.join("real");
        support::make_dir(&real, 0o700);
        let codex = self.dir.join("bin/codex");
        fs::rename(&codex, real.join("codex")).unwrap();
        symlink(LAUNCHER, codex).unwrap();
        if as_child {
            fs::write(real.join("as-child"), "").unwrap();
        }
    }

    fn version(&self, text: &str) {
        fs::write(self.stub("version"), format!("{text}\n")).unwrap();
    }

    fn stub(&self, name: &str) -> PathBuf {
        self.dir.join("stub").join(name)
    }

    /// Set how the stand-in works for one start (s1.2), one seat (s1) or all seats (all).
    fn mode(&self, name: &str, mode: &str) {
        fs::write(self.stub(name), format!("{mode}\n")).unwrap();
    }

    fn go(&self) {
        fs::write(self.stub("go"), "").unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        self.short(&[args, &["--details"]].concat())
    }

    /// The command as a person types it, with the short screen.
    fn short(&self, args: &[&str]) -> Command {
        let mut command = self.home.runner(&self.talk, &self.lead);
        command.args(args).env("HALL_TEST_PAUSE_MS", "1");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        support::output(&mut self.command(args))
    }

    fn start(&self, args: &[&str]) -> Runner {
        Runner::new(&mut self.command(args), &self.dir)
    }

    /// The short result, as `hall result` prints it.
    fn result(&self) -> String {
        exit(&self.home.run(&["result", &self.talk]), 0).to_owned()
    }

    /// The files of start `n`.
    fn started(&self, n: usize, file: &str) -> String {
        let path = self.stub(&format!("start-{n}")).join(file);
        fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
    }

    /// Count the claims. They have no gap, but the folder of a claimed number can come later.
    fn starts(&self) -> usize {
        (1..)
            .take_while(|n| self.stub(&format!("start-{n}.claim")).exists())
            .count()
    }

    /// Wait until this many agents hold.
    fn ready(&self, n: usize) {
        let ready = || (1..=n).all(|n| self.stub(&format!("start-{n}")).join("ready").exists());
        assert!(wait_until(ready), "{} of {n} agents hold.", self.starts());
    }

    fn pid(&self, n: usize, file: &str) -> Pid {
        Pid::from_raw(self.started(n, file).trim().parse().unwrap()).unwrap()
    }

    /// Open a file of the talk in the home, as `-s1.lock`.
    fn file(&self, end: &str) -> fs::File {
        let path = self.home.path.join(format!("{}{end}", self.talk));
        let mut options = fs::File::options();
        // A test can make the file before the runner does.
        options.read(true).append(true).create(true).mode(0o600);
        options.open(path).unwrap()
    }

    /// The number of starts that the runners saved.
    fn saved_starts(&self) -> u64 {
        self.file(".starts").metadata().unwrap().len()
    }
}

/// A process that asks the test before each commit, and waits 3 s for the sign.
#[cfg(debug_assertions)]
struct Commits {
    sink: UnixDatagram,
    gate: PathBuf,
}

#[cfg(debug_assertions)]
impl Commits {
    /// Put such a process in the place of the process of this talk.
    fn hold(play: &mut Play) -> Self {
        play.server.kill();
        let events = play.dir.join("events.sock");
        let sink = UnixDatagram::bind(&events).unwrap();
        sink.set_read_timeout(Some(support::WAIT)).unwrap();
        let mut process = play.home.command(&["serve", "--detached"]);
        process
            .stdin(Stdio::null())
            .env("HALL_TEST_EVENTS", &events)
            .env("HALL_TEST_HOLD", "before_commit");
        play.server = Process(process.spawn().unwrap());
        assert!(play.home.wait_for_answer());
        let gate = play.home.path.join(".test-writer");
        Self { sink, gate }
    }

    fn next(&self) -> String {
        let mut event = [0; 64];
        let size = self.sink.recv(&mut event).unwrap();
        text(&event[..size]).to_owned()
    }

    fn release(&self) {
        self.sink.send_to(b"c", &self.gate).unwrap();
    }

    /// Wait until this many calls that write are open at the same time. A caller that waits for
    /// each answer never has more than one.
    fn together(&self, calls: usize) {
        let mut open = 0;
        let mut held = false;
        let mut end = Instant::now() + support::WAIT;
        while open < calls {
            let left = end.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "{calls} calls did not come together.");
            self.sink.set_read_timeout(Some(left)).unwrap();
            let mut event = [0; 64];
            let size = self.sink.recv(&mut event).unwrap_or_else(|error| {
                panic!("{calls} calls did not come together. Only {open} queued: {error}")
            });
            assert!(Instant::now() < end, "{calls} calls did not come together.");
            match &event[..size] {
                b"queued" => open += 1,
                // The rest of an earlier group.
                b"before_commit" if open == 0 => self.release(),
                b"before_commit" => {
                    assert!(!held, "{calls} calls did not come together.");
                    held = true;
                    // The writer holds for 3 s. Do not let a repeat count as another call.
                    end = end.min(Instant::now() + Duration::from_secs(1));
                }
                _ => (),
            }
        }
        self.sink.set_read_timeout(Some(support::WAIT)).unwrap();
        if held {
            self.release();
        }
    }

    /// Wait for one call that writes, and leave its commit waiting.
    fn wait_for_call(&self) {
        let mut open = false;
        loop {
            match self.next().as_str() {
                "queued" => open = true,
                "before_commit" if open || self.is_queued_late() => return,
                "before_commit" => self.release(),
                _ => (),
            }
        }
    }

    /// The writer can hold at the commit of a call before the word `queued` of this call comes.
    /// It holds for 3 s.
    fn is_queued_late(&self) -> bool {
        let end = Instant::now() + Duration::from_secs(1);
        let mut queued = false;
        while !queued {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            self.sink.set_read_timeout(Some(left)).unwrap();
            let mut event = [0; 64];
            queued = matches!(self.sink.recv(&mut event), Ok(size) if &event[..size] == b"queued");
        }
        self.sink.set_read_timeout(Some(support::WAIT)).unwrap();
        queued
    }

    /// Let each commit go on until this is true.
    fn release_all(&self, mut done: impl FnMut() -> bool) {
        let end = std::time::Instant::now() + support::WAIT;
        let short = Duration::from_millis(20);
        self.sink.set_read_timeout(Some(short)).unwrap();
        while !done() {
            assert!(std::time::Instant::now() < end, "The commits did not end.");
            let mut event = [0; 64];
            if let Ok(size) = self.sink.recv(&mut event)
                && &event[..size] == b"before_commit"
            {
                self.release();
            }
        }
        self.sink.set_read_timeout(Some(support::WAIT)).unwrap();
    }
}

impl Drop for Play {
    fn drop(&mut self) {
        // A runner with a fault can start a process that is no child of the test.
        drop(self.home.stop_on_drop());
        // A failed test must leave no stand-in. Each one leads its own group.
        for n in 1..=self.starts() {
            for file in ["pid", "child"] {
                if let Ok(pid) = fs::read_to_string(self.stub(&format!("start-{n}/{file}")))
                    && let Some(pid) = pid.trim().parse().ok().and_then(Pid::from_raw)
                    && getpgid(Some(pid)).ok() == Some(pid)
                {
                    let _ = kill_process_group(pid, Signal::KILL);
                }
            }
        }
    }
}

/// The runner reaps its own agents before it ends, so this needs no wait.
fn is_reaped(pid: Pid) -> bool {
    test_kill_process(pid).is_err()
}

fn is_gone(pid: Pid) -> bool {
    wait_until(|| test_kill_process(pid).is_err())
}

/// Look at the lock of a seat, and give it back at once.
fn is_free(lock: &fs::File) -> bool {
    let free = lock.try_lock().is_ok();
    if free {
        lock.unlock().unwrap();
    }
    free
}

fn exit(out: &Output, exit: i32) -> &str {
    assert_eq!(out.status.code(), Some(exit), "{out:?}");
    text(if exit == 0 { &out.stdout } else { &out.stderr })
}

const CLAUDE: [&str; 13] = [
    "claude",
    "-p",
    "--restricted",
    "--strict-mcp-config",
    "--permission-mode",
    "dontAsk",
    "--no-session-persistence",
    "--tools",
    "Read,Grep,Glob",
    "--model",
    "opus",
    "--output-format",
    "json",
];
const CODEX: [&str; 37] = [
    "codex",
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

#[test]
fn a_talk_with_both_programs_runs_to_its_result() {
    let play = Play::new(3);
    let work = play.dir.join("-a b");
    support::make_dir(&work, 0o700);
    // A program of the work folder must never start.
    for name in ["claude", "codex"] {
        symlink("/usr/bin/false", work.join(name)).unwrap();
    }
    let mut command = play.command(&[
        "--codex",
        "default=1",
        "--claude",
        "opus=2",
        "--dir",
        "-a b",
    ]);
    command.current_dir(&play.dir).env(
        "PATH",
        format!(":-a b:{}:/usr/bin:/bin", play.dir.join("bin").display()),
    );
    let shared = ["USER", "LOGNAME", "SHELL", "LANG", "LC_ALL"];
    let claude = ["CLAUDE_CONFIG_DIR", "ANTHROPIC_API_KEY"];
    let codex = ["CODEX_HOME", "OPENAI_API_KEY"];
    let secret = "Marker of a private value";
    for name in shared.iter().chain(&claude).chain(&codex).chain(&[
        "CLAUDECODE",
        "AI_AGENT",
        "CODEX_THREAD_ID",
        "GITHUB_TOKEN",
        "HALL_MARK",
        "OTHER_API_KEY",
    ]) {
        command.env(name, secret);
    }
    let runner = Runner::new(&mut command, &play.dir);
    let (code, shown) = runner.end();
    assert_eq!(code, Some(0), "{shown}");

    let talk = &play.talk;
    let folder = work.to_str().unwrap();
    let screen = format!(
        "Talk {talk}, 3 seats.
Starts: at most 36, 0 used.
s1: claude opus
s2: claude opus
s3: codex default
The text of this talk goes to: Anthropic, OpenAI.
Folder that the agents can read: {folder}
A Codex agent can read each file that your user can read, also outside this folder. What it reads can go to OpenAI and to the other agents.
Your private AGENTS.md reaches it.
To run without Codex, add --no-codex to the same command.
"
    );
    assert!(shown.starts_with(&screen), "{shown}");
    let starts = play.starts();
    let per_seat = starts as u64 / 3;
    assert_eq!(starts % 3, 0, "{shown}");
    let result = play.result();
    assert!(result.contains(": TIED. 3 of 3 seats voted.\n"));
    let end = format!(
        "Starts: {starts} of 36.
claude opus: {} tokens, ${:.4}.
codex default: {} tokens.
Total: {} tokens, ${:.4}. The price does not include codex default.
{result}",
        2 * per_seat * 120,
        2.0 * per_seat as f64 * 0.25,
        per_seat * 1050,
        per_seat * (2 * 120 + 1050),
        2.0 * per_seat as f64 * 0.25,
    );
    assert!(shown.ends_with(&end), "{shown}");
    let answers: Vec<_> = shown
        .lines()
        .filter(|line| line.contains(": Saved as e"))
        .collect();
    assert_eq!(answers.len(), starts, "{shown}");
    assert!(
        answers
            .iter()
            .any(|line| line.starts_with("s1 claude opus: Saved as e")
                && line.ends_with(" s, 120 tokens, $0.2500."))
    );
    assert!(
        answers
            .iter()
            .any(|line| line.starts_with("s3 codex default: Saved as e")
                && line.ends_with(" s, 1050 tokens."))
    );

    let mut codex_args = CODEX.map(str::to_owned).to_vec();
    codex_args.extend([folder.into(), "-".into()]);
    let names = |own: [&'static str; 2]| -> BTreeSet<_> {
        shared
            .iter()
            .copied()
            .chain(own)
            .chain(["PATH", "HOME", "TMPDIR"])
            .collect()
    };
    let mut cards = String::new();
    for n in 1..=starts {
        let args: Vec<_> = play.started(n, "args").lines().map(str::to_owned).collect();
        let is_claude = args[0] == "claude";
        assert_eq!(is_claude, play.started(n, "seat") != "s3\n");
        let (expected, own) = if is_claude {
            (CLAUDE.map(str::to_owned).to_vec(), claude)
        } else {
            (codex_args.clone(), codex)
        };
        assert_eq!(args, expected);
        // The shell of the stand-in adds these four names itself.
        let env = play.started(n, "env");
        let found: BTreeSet<_> = env
            .lines()
            .filter(|name| !["PWD", "OLDPWD", "SHLVL", "_"].contains(name))
            .collect();
        assert_eq!(found, names(own));
        assert_eq!(play.started(n, "folder").trim_end(), folder);
        cards.push_str(&play.started(n, "card"));
    }
    assert!(cards.contains(QUESTION));
    assert!(!play.dir.join("marker").exists() && !work.join("marker").exists());

    // The lines before the result and the log have no word, no code and no text of the talk.
    let log = fs::read_to_string(play.home.path.join("serve.log")).unwrap();
    let output = shown.strip_suffix(&result).unwrap().to_owned() + &log;
    for marker in play.words.iter().map(String::as_str).chain([
        play.lead.as_str(),
        "Stub fact",
        "Stub reason",
        "A=7",
        "In the box.",
        "Where is",
        secret,
    ]) {
        assert!(!output.contains(marker), "{marker}");
    }
    assert!(!output.contains(&format!("{talk}-s")));
    let again = play.run(&["--claude", "opus=1"]);
    assert_eq!(exit(&again, 3), result);
    assert_eq!(play.starts(), starts);
}

/// The reviewers write, the author answers, and the reviewers vote.
#[test]
fn a_review_runs_from_its_findings_to_the_short_result() {
    let play = Play::of("review", 3, &[]);
    // An answer in the escapes of JSON.
    let findings = ["Page 2 names no load.", "Page 5 names no person."];
    play.mode("s1.1", &format!("text\nfinding\\n{}", findings[0]));
    play.mode("s2.1", &format!("text\nfinding\\n{}", findings[1]));
    play.mode("s3", "answer\nRight. I add it.");
    let args = ["--claude", "opus=2", "--codex", "default=1"];
    let (code, shown) = Runner::new(&mut play.short(&args), &play.dir).end();
    assert_eq!(code, Some(0), "{shown}");

    // Two findings, one author and two ballots, with no second try.
    assert_eq!(play.starts(), 5, "{shown}");
    let author = play.started(3, "card");
    assert_eq!(play.started(3, "seat").trim(), "s3");
    assert!(
        findings.iter().all(|text| author.contains(text)),
        "{author}"
    );
    for vote in [4, 5] {
        let card = play.started(vote, "card");
        assert_eq!(card.matches("Right. I add it.").count(), 2, "{card}");
    }
    let steps = [
        "(findings) waits for s1, s2.",
        "(answers, round 1 of 1) waits for s3.",
        "(vote) waits for s1, s2.",
    ];
    for step in steps {
        assert!(shown.contains(step), "No line: {step}\n{shown}");
    }

    // The stand-in gives each finding a 7.
    let result = play.result();
    assert!(
        result.contains(": ANSWERED. 2 of 2 seats voted."),
        "{result}"
    );
    assert!(
        result.contains("\n2 findings. The heaviest: A 7.0, B 7.0.\n"),
        "{result}"
    );
    assert!(
        result.contains("\nOpen: each finding has an answer.\n"),
        "{result}"
    );
    assert!(shown.ends_with(&result), "{shown}");
}

/// An objection of one group and a refused answer of the other one. The runner shows neither.
#[test]
fn the_runner_shows_no_text_of_a_group() {
    let play = Play::open(6, &["--groups", "2"]);
    // The fourth start of a seat is for its objection.
    play.mode(
        "s1.4",
        "text\nobjection --to A\\nMarker of the first group.",
    );
    play.mode("s2.4", "text\nMarker with no right word.");
    let (code, shown) = play.start(&["--claude", "opus=6"]).end();
    assert_eq!(code, Some(0), "{shown}");
    assert!(shown.contains("s2 claude opus: Try 1 of 3 failed. The hall refused the answer."));
    assert!(!shown.contains("Marker"), "{shown}");
    let result = play.result();
    assert!(shown.ends_with(&result), "{shown}");
    // The stand-in gives each option a 7.
    let line = " Top of each group: A and B, A and B.\n";
    assert!(result.contains(line), "{result}");
    assert!(
        result.contains("\nOpen: 1 objection has no answer.\n"),
        "{result}"
    );
}

/// The author is an agent with its own window, so the runner has no model for the last seat.
#[test]
fn a_review_waits_for_an_author_that_the_runner_does_not_carry() {
    let play = Play::of("review", 4, &[]);
    for n in 1..=3 {
        let text = format!("text\nfinding\\nPage {n} names no load.");
        play.mode(&format!("s{n}.1"), &text);
    }
    let runner = play.start(&["--claude", "opus=3"]);
    runner.says("This runner does not carry s4.\n");
    runner.says("(answers, round 1 of 1) waits for s4.");
    // The runner looks each second.
    std::thread::sleep(Duration::from_millis(2500));
    assert!(!runner.text().contains("Step 3 "), "{}", runner.text());
    assert!(!why(&play).contains(" silent"));
    assert_eq!(play.starts(), 3);

    let word = &play.words[3];
    let card = play.home.run(&["next", word]);
    let (_, form) = exit(&card, 0).split_once("\nRUN\nhall say ").unwrap();
    let (head, form) = form.split_once(" <<'").unwrap();
    let (end, form) = form.split_once("'\n").unwrap();
    let (body, _) = form.split_once(&format!("\n{end}\n")).unwrap();
    let empty = "your text, at most 400 characters";
    assert_eq!(body.matches(empty).count(), 3, "{body}");
    let mut input = tempfile::tempfile().unwrap();
    write!(input, "{}", body.replace(empty, "Right. I add it.")).unwrap();
    input.rewind().unwrap();
    let args: Vec<_> = ["say"].into_iter().chain(head.split(' ')).collect();
    let saved = support::output_with_input(&mut play.home.command(&args), input.into());
    assert!(exit(&saved, 0).starts_with("Saved"), "{saved:?}");

    let (code, shown) = runner.end();
    assert_eq!(code, Some(0), "{shown}");
    let result = play.result();
    assert!(
        result.contains(": ANSWERED. 3 of 3 seats voted."),
        "{result}"
    );
    assert!(
        result.contains("\nOpen: each finding has an answer.\n"),
        "{result}"
    );
    assert!(shown.ends_with(&result), "{shown}");
    // Three findings and three ballots, and no start for the author.
    assert_eq!(play.starts(), 6, "{shown}");
}

#[test]
fn the_runner_never_ends_with_the_long_view() {
    let play = Play::new(3);
    let args = ["--claude", "opus=3"];
    let out = support::output(&mut play.short(&args));
    let short = play.result();
    let details = play.home.run(&["result", &play.talk, "--details"]);
    let details = exit(&details, 0);
    let is_long = |text: &str| text.contains("\nVOTES, ");
    assert!(is_long(details) && !is_long(&short), "{details}");
    let shown = exit(&out, 0);
    assert!(shown.ends_with(&short), "{shown}");
    let command = format!("hall result {}", play.talk);
    assert_eq!(shown.matches(&command).count(), 1, "{shown}");
    for more in [&["--details"][..], &["--json"], &["--details", "--json"]] {
        let out = support::output(&mut play.short(&[&args[..], more].concat()));
        let shown = exit(&out, 3);
        if more.contains(&"--json") {
            let value: Value = serde_json::from_str(shown).unwrap();
            assert_eq!(value, json!({"exit":3, "text":short}));
        } else {
            assert_eq!(shown, short);
        }
    }
}

#[test]
fn json_has_one_response_and_no_folder_stays() {
    let play = Play::new(3);
    let thought = "Marker of a thought";
    let thoughts = format!(
        r#"before
{{"type":"item.completed","item":{{"type":"reasoning","text":"{thought}"}}}}
{{"type":"item.updated","item":{{"type":"todo_list","items":[{{"text":"{thought}"}}]}}}}"#
    );
    play.mode("s3", &thoughts);
    let args = ["--claude", "opus=1", "--claude", "small=1"];
    let out = play.run(&[&args[..], &["--codex", "default=1", "--json"]].concat());
    let shown = exit(&out, 0);
    assert_eq!(shown.lines().count(), 1);
    assert!(out.stderr.is_empty(), "{out:?}");
    let value: Value = serde_json::from_str(shown).unwrap();
    let starts = play.starts();
    let part = starts as u64 / 3;
    assert_eq!(
        value,
        json!({"exit":0, "text":play.result(),
        "data":{"talk":play.talk, "starts":starts, "cap":36, "models":[
            {"program":"claude", "model":"opus", "tokens":part * 120, "price":part as f64 * 0.25},
            {"program":"claude", "model":"small", "tokens":part * 120, "price":part as f64 * 0.25},
            {"program":"codex", "model":"default", "tokens":part * 1050, "price":null},
        ], "not_in_totals":0}})
    );
    let mut all = shown.to_owned();
    all += &fs::read_to_string(play.home.path.join("serve.log")).unwrap();
    all += text(&play.home.run(&["result", &play.talk]).stdout);
    (1..=starts).for_each(|n| all += &play.started(n, "card"));
    assert!(all.contains("Stub fact of s3.") && !all.contains(thought));

    let folder = PathBuf::from(play.started(1, "folder").trim_end());
    assert!(
        folder.starts_with(play.dir.join("tmp")),
        "{}",
        folder.display()
    );
    assert!(!folder.exists());
    let claude = (1..=starts).find(|&n| play.started(n, "seat") == "s1\n");
    let args = play.started(claude.unwrap(), "args");
    let args: Vec<_> = args.lines().collect();
    assert_eq!(args[7..9], ["--tools", ""]);
}

#[test]
fn a_wrong_folder_model_or_program_starts_nothing() {
    let play = Play::new(3);
    symlink(&play.home.path, play.dir.join("link")).unwrap();
    fs::write(play.dir.join("file"), "").unwrap();
    support::make_dir(&play.home.path.join("inner"), 0o700);
    let path = |name: &str| play.dir.join(name).to_str().unwrap().to_owned();
    for (folder, reason) in [
        (path("state"), "holds the home"),
        (path("state/inner"), "holds the home"),
        (path("link"), "holds the home"),
        (path("link/inner"), "holds the home"),
        (path("."), "holds the home"),
        ("/".into(), "holds the home"),
        (path("file"), "is no folder"),
        (path("absent"), "is no folder"),
    ] {
        let out = play.run(&["--claude", "opus=1", "--dir", &folder]);
        assert!(exit(&out, 2).contains(reason), "{folder}");
    }
    for folder in ["state", "state/inner", "link", "link/inner"] {
        let mut command = play.command(&["--claude", "opus=1"]);
        command.env("TMPDIR", path(folder));
        assert_eq!(
            exit(&support::output(&mut command), 5),
            "The temporary folder lies in the home of the hall. Set TMPDIR to another folder.\n",
            "{folder}"
        );
    }
    for model in [
        "-m=1", "--help=1", "a b=1", "a\nb=1", "$(id)=1", "=1", "opus=0", "opus",
    ] {
        for flag in ["--claude", "--codex"] {
            let out = play.run(&[flag, model]);
            let shown = exit(&out, 2);
            assert!(shown.contains(flag) && !shown.contains("$(id)"), "{shown}");
        }
    }
    let word = format!("{}=1", play.words[0]);
    let out = play.run(&["--claude", &word]);
    assert!(!exit(&out, 2).contains(&play.words[0]));
    for (args, reason) in [
        (&[][..], "Give at least one --claude or --codex."),
        (
            &["--claude", "opus=2", "--codex", "default=2"][..],
            "models for 4 seats, but",
        ),
        (
            &["--claude", "opus=1", "--width", "0"][..],
            "from 1 to 50 for --width",
        ),
        (
            &["--claude", "opus=1", "--retries", "6"][..],
            "from 0 to 5 for --retries",
        ),
        (&["--claude", "opus=1", "--starts", "0"][..], "for --starts"),
    ] {
        assert!(exit(&play.run(args), 2).contains(reason), "{args:?}");
    }
    let wanted = format!("Run hall run {} --claude opus=2 --no-codex.", play.talk);
    let out = play.run(&["--codex", "default=2", "--no-codex"]);
    assert!(exit(&out, 2).contains(&wanted));

    // A program that only a relative folder has does not count.
    let out = support::output(
        play.command(&["--claude", "opus=1"])
            .current_dir(play.dir.join("bin"))
            .env("PATH", ":.:../bin:/usr/bin:/bin"),
    );
    assert!(exit(&out, 2).contains("The program claude is in no absolute folder of PATH."));
    assert_eq!(play.starts(), 0);
}

#[test]
fn an_absent_or_damaged_words_file_names_the_next_command() {
    let play = Play::new(3);
    let file = play.home.path.join(format!("{}.words", play.talk));
    let right = fs::read_to_string(&file).unwrap();
    for text in [
        None,
        Some(right.replace("s2 ", "s2 x")),
        Some("lead x\n".into()),
    ] {
        match text {
            Some(text) => fs::write(&file, text).unwrap(),
            None => fs::rename(&file, play.dir.join("moved")).unwrap(),
        }
        if !file.exists() {
            let out = play.run(&["--claude", "opus=3"]);
            assert!(exit(&out, 5).contains("Run hall serve --stop."));
            fs::rename(play.dir.join("moved"), &file).unwrap();
            continue;
        }
        let out = play.run(&["--claude", "opus=3"]);
        let shown = exit(&out, 5);
        assert!(shown.contains("is absent or damaged. Run hall serve --stop."));
        assert!(out.stdout.is_empty(), "{out:?}");
        assert!(!shown.contains(&play.words[1]));
    }
    // A count that the hall did not write stops each start.
    fs::write(&file, right).unwrap();
    let count = play.home.path.join(format!("{}.starts", play.talk));
    fs::write(&count, "7").unwrap();
    fs::set_permissions(&count, fs::Permissions::from_mode(0o600)).unwrap();
    let out = play.run(&["--claude", "opus=3"]);
    assert!(exit(&out, 5).starts_with("The hall can not read the number of starts in "));
    fs::remove_file(&count).unwrap();
    symlink(play.dir.join("other"), &count).unwrap();
    assert_eq!(play.run(&["--claude", "opus=3"]).status.code(), Some(5));
    assert_eq!(play.starts(), 0);
}

#[test]
fn an_order_in_a_vote_ends_the_agents_and_asks_the_seats_again() {
    let play = Play::new(3);
    // The third start of each seat is its first vote.
    for seat in ["s1.3", "s2.3", "s3.3"] {
        play.mode(seat, "hold");
    }
    play.mode("s1.1", "hold");
    let runner = play.start(&["--claude", "opus=3"]);
    assert!(wait_until(|| play.stub("s1-1").exists()));
    let order = |text: &str| {
        let out = play
            .home
            .run(&["order", text, "--talk", &play.talk, "--lead", &play.lead]);
        exit(&out, 0).to_owned()
    };
    // An order in the first step: the old card gets a refusal, and this is no failed try.
    runner.says("s3 claude opus: Saved as e");
    runner.says("s2 claude opus: Saved as e");
    order("Think of the spare key.");
    play.go();
    runner.says("s1 claude opus: An order came before this answer. The seat gets a new card.");
    fs::remove_file(play.stub("go")).unwrap();
    // s1 needed one more start, so its first vote is its fourth start.
    fs::rename(play.stub("s1.3"), play.stub("s1.4")).unwrap();

    let votes = |k: [usize; 3]| (0..3).all(|i| play.stub(&format!("s{}-{}", i + 1, k[i])).exists());
    assert!(wait_until(|| votes([4, 3, 3])), "{}", runner.text());
    let old: Vec<_> = (play.starts() - 2..=play.starts()).collect();
    assert!(wait_until(|| old
        .iter()
        .all(|&n| play.stub(&format!("start-{n}/ready")).exists())));
    assert!(order("Think of the door too.").contains("starts again"));
    // Nobody gives a sign to the old agents, so only the runner can end them.
    for &n in &old {
        assert!(is_gone(play.pid(n, "pid")), "{n}");
    }
    let (code, shown) = runner.end();
    assert_eq!(code, Some(0), "{shown}");
    assert!(!shown.contains("failed"), "{shown}");
    assert!(votes([5, 4, 4]));
    let last = play.started(play.starts(), "card");
    assert!(last.contains("Think of the door too."));
}

#[test]
fn a_tool_that_the_hall_does_not_know_ends_the_seat() {
    let play = Play::new(3);
    let line = r#"{"type":"item.started","item":{"id":"item_2","type":"web_search","query":"","action":{"type":"other"}}}"#;
    play.mode("s1", &format!("raw\n{line}"));
    let answer = r#"{"type":"item.completed","item":{"type":"agent_message","text":"pass"}}"#;
    play.mode(
        "s2",
        &format!(
            "raw\n{answer}\n{{\"type\":\"\\u001b[31m{}\"}}",
            "x".repeat(60)
        ),
    );
    play.mode("s3", "raw\nhello");
    let runner = play.start(&["--codex", "default=3"]);
    for (seat, kind) in [
        ("s1", "web_search"),
        ("s2", &*format!("\\u{{1b}}[31m{}...", "x".repeat(27))),
        ("s3", "no JSON object"),
    ] {
        runner.says(&format!(
            "{seat} codex default: The hall ended this agent, because it reported '{kind}'. The hall does not permit that. This seat gets no more start in this run."
        ));
    }
    for n in 1..=3 {
        assert!(is_gone(play.pid(n, "pid")));
    }
    // No seat gets a new start, so nobody is left who can answer.
    let (code, shown) = runner.end();
    assert_eq!(code, Some(0), "{shown}");
    assert!(shown.contains("Step 1 (facts) closed with no answer from s1, s2, s3."));
    let result = play.home.run(&["result", &play.talk]);
    assert!(exit(&result, 0).contains(&format!("{}: TOO_FEW.", play.talk)));
    assert!(!shown.contains("Saved as"), "{shown}");
    assert_eq!(play.starts(), 3);
}

#[test]
fn a_seat_with_an_unknown_tool_gets_no_start_in_a_later_step_or_after_an_order() {
    let play = Play::new(3);
    play.mode("s1.1", "raw\n{\"type\":\"web_search\"}");
    // The second start of s2 is in the second step.
    play.mode("s2.2", "hold");
    let runner = play.start(&["--codex", "default=3"]);
    assert!(
        wait_until(|| play.stub("s2-2").exists()),
        "{}",
        runner.text()
    );
    let order = ["order", "Think of the spare key.", "--talk", &play.talk];
    let order = [&order[..], &["--lead", &play.lead]].concat();
    exit(&play.home.run(&order), 0);
    play.go();
    let (code, shown) = runner.end();
    assert_eq!(code, Some(0), "{shown}");
    assert!(!play.stub("s1-2.claim").exists(), "{shown}");
    let line = "s2 codex default: An order came before this answer. The seat gets a new card.\n";
    assert_eq!(shown.matches(line).count(), 1, "{shown}");
    // The step before the order, the step of the order and each later step go on without s1.
    let closed: Vec<_> = shown
        .lines()
        .filter(|line| line.contains(" closed with no answer from "))
        .collect();
    let steps = [
        "Step 1 (facts) closed with no answer from s1.",
        "Step 2 (options) closed with no answer from s1.",
        "Step 3 (first vote) closed with no answer from s1.",
        "Step 4 (objections, round 1 of 2) closed with no answer from s1.",
        "Step 5 (last vote) closed with no answer from s1.",
    ];
    assert_eq!(closed, steps, "{shown}");
}

#[test]
fn items_without_a_tool_do_not_end_the_seat() {
    let play = Play::new(3);
    let item = |item: Value| json!({"type":"item.completed","item":item}).to_string();
    let error = |text: &str| item(json!({"type":"error","message":text}));
    let thought = "Marker of a thought";
    for (seat, items) in [
        ("s1", vec![item(json!({"type":"reasoning","text":thought}))]),
        (
            "s2",
            vec![item(json!({"type":"todo_list","items":[{"text":thought}]}))],
        ),
        (
            "s3",
            vec![
                error("No \u{1b}[31mcolor."),
                error(&play.words[0]),
                error("Third."),
                error("Fourth."),
            ],
        ),
    ] {
        play.mode(seat, &format!("before\n{}", items.join("\n")));
    }
    let runner = play.start(&["--codex", "default=3"]);
    for n in 1..=3 {
        runner.says(&format!("s{n} codex default: Saved as e"));
    }
    let shown = runner.stop();
    let notes = "s3 codex default: Codex reported: No \\u{1b}[31mcolor.
s3 codex default: Codex reported an error.
s3 codex default: Codex reported: Third.
s3 codex default: Saved as e";
    // Answers that are saved together can show a line of another seat between these.
    let own: Vec<_> = shown
        .lines()
        .filter(|line| line.starts_with("s3 "))
        .collect();
    assert!(own.join("\n").contains(notes), "{shown}");
    assert!(
        !shown.contains(thought) && !shown.contains("Fourth"),
        "{shown}"
    );
}

#[test]
fn an_empty_answer_shows_the_last_error_text_one_time() {
    let play = Play::new(3);
    let error = json!({"type":"error","message":"No contact."});
    let note = json!({"type":"item.completed","item":{"type":"error","message":"No contact."}});
    let done = json!({"type":"turn.completed"});
    // This mode goes on until the test permits the end.
    play.go();
    play.mode("s1", &format!("raw\n{error}\n{done}"));
    play.mode("s2", &format!("raw\n{note}\n{error}\n{done}"));
    let runner = play.start(&["--codex", "default=2", "--retries", "0"]);
    runner
        .says("s1 codex default: Try 1 of 1 failed. It gave no answer. It reported: No contact.\n");
    runner.says(
        "s2 codex default: Codex reported: No contact.
s2 codex default: Try 1 of 1 failed. It gave no answer.\n",
    );
    // Both texts are faults of the program, also the one that a note shows.
    let (code, shown) = runner.end();
    assert_eq!(code, Some(1), "{shown}");
    assert!(shown.contains("\nNo agent of codex could work: s1, s2.\n"));
}

#[test]
fn a_refused_answer_gets_a_new_start_with_the_reason() {
    let play = Play::new(3);
    play.mode("s1.1", "text\nMarker of a wrong form.");
    play.mode(
        "s2",
        "text\nfact\\nMarker with SEATWORD."
            .replace("SEATWORD", &play.words[2])
            .as_str(),
    );
    play.mode("s3.1", "fail\nNo login for this program.");
    play.mode("s3.2", "fail");
    for next in ["s1.3", "s2.4", "s3.4"] {
        play.mode(next, "hold");
    }
    let runner = play.start(&["--claude", "opus=3"]);
    runner.says("s1 claude opus: Try 1 of 3 failed. The hall refused the answer. The answer does not start with the right word. Write nothing before it.");
    runner.says("s1 claude opus: Saved as e");
    runner.says("s2 claude opus: Try 3 of 3 failed. The hall refused the answer. Not saved: answer contains a seat or lead word. Remove it and send the request again.");
    runner.says("s2 claude opus: This seat gives no answer in this step.");
    runner.says("s3 claude opus: Try 1 of 3 failed. The program ended with exit 3 and no full answer. Its last error line: No login for this program.");
    runner.says("s3 claude opus: Saved as e");
    // The step does not wait for its time limit.
    runner.says("Step 1 (facts) closed with no answer from s2.");
    let next = || (9..=11).all(|n| play.stub(&format!("start-{n}/ready")).exists());
    assert!(wait_until(next), "{}", runner.text());
    let result = play.home.run(&["due", &play.talk]);
    let line = "No answer in step 1 (facts): s2. The lead saved this for s2.\n";
    assert!(exit(&result, 0).contains(line));
    let shown = runner.stop();
    assert!(!shown.contains("Marker"), "{shown}");
    assert!(!shown.contains("Use this first line"), "{shown}");
    assert_eq!(play.starts(), 2 + 3 + 3 + 3, "{shown}");
    let mut reasons = 0;
    for n in 1..=play.starts() {
        let card = play.started(n, "card");
        for hidden in [
            "Marker",
            &play.words[0],
            &play.words[1],
            &play.words[2],
            &play.lead,
            "hall ",
        ] {
            assert!(!card.contains(hidden), "{hidden}");
        }
        assert!(!card.contains(&format!("{}-s", play.talk)));
        if let Some((_, end)) = card.split_once("\nThe last answer of this seat was refused.\n") {
            reasons += 1;
            assert!(
                end == "The answer does not start with the right word. Write nothing before it.\nUse this first line, and write your text on the next line:\nfact\nWrite a new answer in the answer form.\n"
                    || end
                        == "Not saved: answer contains a seat or lead word. Remove it and send the request again.\nWrite a new answer in the answer form.\n",
                "{end}"
            );
        }
    }
    assert_eq!(reasons, 3);
}

#[cfg(debug_assertions)]
#[test]
fn a_time_limit_ends_the_agent_and_its_child_but_no_other_program() {
    let play = Play::new(3);
    play.mode("s1", "child");
    // A Codex that reports errors without end gets no more time.
    play.mode("s2", "errors");
    let other = Process(Command::new("/bin/sleep").arg("30").spawn().unwrap());
    let args = ["--claude", "opus=1", "--codex", "default=1"];
    let mut command = play.command(&[&args[..], &["--retries", "0"]].concat());
    command.env("HALL_TEST_AGENT_MS", "1500");
    let runner = Runner::new(&mut command, &play.dir);
    play.ready(2);
    for n in 1..=2 {
        assert!(test_kill_process(play.pid(n, "child")).is_ok());
    }
    for (seat, reported, last) in [
        (
            "s1 claude opus",
            "",
            "This seat gives no answer in this step.",
        ),
        (
            "s2 codex default",
            " It reported: Reconnecting.",
            "This seat has no try left in this step.",
        ),
    ] {
        runner.says(&format!(
            "{seat}: Try 1 of 1 failed. It reached its time limit after 1 s.{reported}\n"
        ));
        runner.says(&format!("{seat}: {last}"));
    }
    for n in 1..=2 {
        assert!(is_gone(play.pid(n, "pid")) && is_gone(play.pid(n, "child")));
    }
    assert!(test_kill_process(Pid::from_child(&other.0)).is_ok());
    // Only the program that reported an error is out of order.
    let (code, shown) = runner.end();
    assert_eq!(code, Some(1), "{shown}");
    assert!(shown.contains("\nNo agent of codex could work: s2.\n"));
    assert!(!shown.contains("No agent of claude"), "{shown}");
    let why = why(&play);
    assert!(
        why.contains("silent: s1 gives no answer in step 1"),
        "{why}"
    );
    assert!(!why.contains("silent: s2"), "{why}");
}

#[cfg(not(debug_assertions))]
#[test]
fn a_release_runner_has_no_test_switches() {
    let play = Play::new(3);
    let mut command = play.command(&["--claude", "opus=1"]);
    command.env("HALL_TEST_AGENT_MS", "1");
    let kept = play.dir.join("kept");
    support::make_dir(&kept, 0o700);
    command.env("HALL_TEST_REFUSED", &kept);
    play.mode("s1.1", "text\nA wrong form.");
    let runner = Runner::new(&mut command, &play.dir);
    runner.says("s1 claude opus: Try 1 of 3 failed. The hall refused the answer.");
    runner.says("s1 claude opus: Saved as e");
    runner.stop();
    assert_eq!(fs::read_dir(kept).unwrap().count(), 0);
}

#[cfg(debug_assertions)]
#[test]
fn a_test_can_keep_each_refused_answer_in_a_private_file() {
    const LONG: usize = 128 * 1024 + 1;
    let play = Play::new(3);
    let kept = play.dir.join("kept");
    support::make_dir(&kept, 0o700);
    play.mode("s1.1", "text\nMarker of a wrong form.");
    play.mode("s1.2", &format!("text\n{}", "m".repeat(LONG)));
    let mut command = play.command(&["--claude", "opus=1"]);
    command.env("HALL_TEST_REFUSED", &kept);
    let runner = Runner::new(&mut command, &play.dir);
    runner.says("s1 claude opus: Saved as e");
    let shown = runner.stop();
    // No message of this test shows a kept text.
    assert!(!shown.contains("Marker") && !shown.contains("mmm"));
    assert_eq!(fs::read_dir(&kept).unwrap().count(), 2);
    for (name, right) in [
        ("s1-1.txt", "Marker of a wrong form."),
        ("s1-2.txt", &"m".repeat(LONG)),
    ] {
        let path = kept.join(name);
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{name}");
        assert!(fs::read_to_string(path).unwrap() == right, "{name}");
    }
}

#[test]
fn a_second_runner_starts_no_second_agent_and_the_cap_holds_over_both() {
    let play = Play::new(3);
    play.mode("all", "hold");
    let mut first = play.start(&["--claude", "opus=3"]);
    play.ready(3);
    let line = |n| format!("An agent of the earlier runner still works on s{n}.");
    let second = play.start(&["--claude", "opus=3"]);
    (1..=3).for_each(|n| second.says(&line(n)));
    assert!(second.text().contains("Starts: at most 36, 3 used."));
    assert!(second.stop().contains("Stopped. 0 agents ended."));

    first.process.kill();
    let third = play.start(&["--claude", "opus=3", "--starts", "5"]);
    (1..=3).for_each(|n| third.says(&line(n)));
    assert_eq!(play.starts(), 3);
    for n in 1..=3 {
        assert!(test_kill_process(play.pid(n, "pid")).is_ok());
    }
    play.go();
    let (code, shown) = third.end();
    assert_eq!(code, Some(1), "{shown}");
    assert!(
        shown.ends_with(
            "The runner reached its cap of starts (5). Run the same command with --starts 14.\n"
        ),
        "{shown}"
    );
    let missing = |n| {
        format!(
            "\nNot in these totals: {n} starts. Another runner made them, their agents gave no token count, \
             or a crash left them counted without agents.\n"
        )
    };
    assert!(shown.contains(&missing(3)), "{shown}");
    for n in 1..=3 {
        assert_eq!(shown.matches(&line(n)).count(), 1);
    }
    assert_eq!(play.starts(), 5);

    let last = play.start(&["--claude", "opus=3", "--starts", "7"]);
    let (code, shown) = last.end();
    assert_eq!(code, Some(1), "{shown}");
    assert!(shown.contains("Starts: at most 7, 5 used."));
    assert!(shown.contains("--starts 16."));
    assert!(shown.contains(&missing(5)), "{shown}");
    assert_eq!(play.starts(), 7);
}

#[test]
fn the_totals_name_the_starts_that_another_runner_made_later() {
    let play = Play::new(3);
    play.mode("all", "hold");
    let first = play.start(&["--claude", "opus=1"]);
    play.ready(1);
    let second = play.start(&["--claude", "opus=3"]);
    play.ready(3);
    let shown = first.stop();
    assert!(shown.contains("\nStarts: 3 of 36.\n"), "{shown}");
    assert!(
        shown.contains("\nNot in these totals: 3 starts. "),
        "{shown}"
    );
    second.stop();
}

#[test]
fn a_launcher_that_closes_its_files_does_not_free_the_seat() {
    for as_child in [false, true] {
        let play = Play::new(3);
        play.launcher(as_child);
        play.mode("all", "hold");
        let args = ["--codex", "default=1"];
        let mut first = play.start(&args);
        play.ready(1);
        first.process.kill();
        if as_child {
            // Only the real program is left, and it never had another file of the runner.
            let launcher = fs::read_to_string(play.dir.join("real/launcher")).unwrap();
            let launcher = Pid::from_raw(launcher.trim().parse().unwrap()).unwrap();
            kill_process(launcher, Signal::KILL).unwrap();
            assert!(is_gone(launcher));
        }
        let second = play.start(&args);
        // The second runner asks each second.
        std::thread::sleep(Duration::from_millis(2500));
        assert!(test_kill_process(play.pid(1, "pid")).is_ok());
        assert_eq!(play.starts(), 1, "{}", second.text());
        second.says("An agent of the earlier runner still works on s1.");
        play.go();
        second.says("s1 codex default: Saved as e");
        second.stop();
        assert_eq!(play.starts(), 2);
    }
}

fn call(play: &Play, request: Value) -> Value {
    let mut peer = UnixStream::connect(play.home.path.join("hall.sock")).unwrap();
    peer.set_read_timeout(Some(support::WAIT)).unwrap();
    peer.set_write_timeout(Some(support::WAIT)).unwrap();
    let hello = json!({"protocol": support::PROTOCOL});
    let request = json!({"door": "relay", "call": request});
    peer.write_all(format!("{hello}\n{request}\n").as_bytes())
        .unwrap();
    let mut lines = BufReader::new(peer).lines().skip(1);
    serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap()
}

fn ok(play: &Play, request: Value) -> Value {
    let reply = call(play, request);
    assert_eq!(reply["exit"], 0, "{reply}");
    reply["data"].clone()
}

fn next(play: &Play, i: usize) -> Value {
    ok(play, json!({"op":"next", "word":play.words[i]}))["code"].clone()
}

fn fill_with_cards(play: &Play, rows: usize) {
    ok(
        play,
        json!({"op":"join", "word":play.words[0], "family":"claude"}),
    );
    for n in 1..rows {
        assert!(next(play, 0).is_string());
        ok(
            play,
            json!({"op":"order", "talk":play.talk, "lead":play.lead,
            "id":format!("fill-{n}"), "text":format!("Check the map of room {n}."),
            "retire":n.checked_sub(1).filter(|&n| n > 0)}),
        );
    }
}

const FULL_SEAT_LINE: &str = "s1 claude opus: This seat has reached its limit of rows.";

#[test]
fn a_full_card_refuses_only_one_seat_and_a_new_run_starts_no_agent_for_it() {
    let play = Play::new(3);
    fill_with_cards(&play, 197);
    play.mode("all", "hold");
    let runner = Runner::new(&mut play.short(&["--claude", "opus=3"]), &play.dir);
    runner.says(FULL_SEAT_LINE);
    play.ready(2);
    assert!(wait_until(
        || why(&play).contains("silent: s1 gives no answer in step 1")
    ));
    let shown = runner.stop();
    assert_eq!(shown.matches(FULL_SEAT_LINE).count(), 1, "{shown}");

    // On restart in step 1 the hall refuses the card again. The runner bars it for this run.
    play.mode("all", "auto");
    let out = play.run(&["--claude", "opus=3"]);
    let shown = exit(&out, 0);
    assert_eq!(shown.matches(FULL_SEAT_LINE).count(), 1, "{shown}");
    assert!(!shown.contains("Not known if saved"), "{shown}");
    assert!(play.starts() > 2);
    assert_eq!(play.saved_starts(), play.starts() as u64);
    for n in 1..=play.starts() {
        assert_ne!(play.started(n, "seat").trim(), "s1");
    }
}

#[test]
fn a_new_run_starts_a_seat_that_has_room_for_a_ballot_but_not_three_facts() {
    let play = Play::new(3);
    fill_with_cards(&play, 197);
    let first = play.run(&["--claude", "opus=3", "--starts", "2"]);
    assert!(exit(&first, 1).contains("reached its cap of starts (2)"));
    assert!(why(&play).contains("silent: s1 gives no answer in step 1"));

    // Close options after the first runner ends. It must not mark s1 silent in the vote.
    ok(
        &play,
        json!({"op":"silent", "talk":play.talk, "lead":play.lead, "seat":1}),
    );
    for i in 1..3 {
        ok(
            &play,
            json!({"op":"say", "code":next(&play, i), "body":"pass"}),
        );
    }

    play.mode("s2.2", "on\nfirst-vote");
    play.mode("s3.2", "on\nfirst-vote");
    let runner = play.start(&["--claude", "opus=3"]);
    runner.says("s1 claude opus: Saved as e");
    fs::write(play.stub("first-vote"), "").unwrap();
    let (code, shown) = runner.end();
    assert_eq!(code, Some(0), "{shown}");
    let start = (3..=play.starts())
        .find(|&n| play.started(n, "seat").trim() == "s1")
        .expect("The seat must start for its ballot.");
    assert!(
        play.started(start, "card")
            .contains("score A=NUMBER B=NUMBER")
    );
}

#[test]
fn a_full_answer_refuses_only_one_seat_and_the_other_agents_save_their_work() {
    let play = Play::new(3);
    fill_with_cards(&play, 195);
    // Keep a code for the facts step. Its late answer can use the last rows while agents work.
    let late_code = next(&play, 0);
    for i in 1..3 {
        ok(
            &play,
            json!({"op":"say", "code":next(&play, i),
            "body":format!("fact\nMap {i} shows a gate.")}),
        );
    }
    ok(
        &play,
        json!({"op":"silent", "talk":play.talk, "lead":play.lead, "seat":1}),
    );
    play.mode("s1.1", "on\nfirst");
    play.mode("s2.1", "hold");
    play.mode("s3.1", "hold");
    let runner = play.start(&["--claude", "opus=3"]);
    let held = || {
        (1..=3)
            .filter(|n| play.stub(&format!("start-{n}/ready")).exists())
            .count()
            == 2
    };
    assert!(wait_until(held), "{}", runner.text());
    let late = call(
        &play,
        json!({"op":"say", "code":late_code,
        "body":"fact\nThe door is open.\n---\nfact\nThe gate is blue.\n---\nfact\nThe map is new."}),
    );
    assert_eq!(late["exit"], 3, "{late}");
    assert!(late["data"]["entry"].is_number(), "{late}");
    fs::write(play.stub("first"), "").unwrap();
    runner.says(FULL_SEAT_LINE);
    let card = call(&play, json!({"op":"next", "word":play.words[0]}));
    assert_eq!(card["exit"], 5, "{card}");
    assert_eq!(card["data"]["limit"], "seat", "{card}");
    play.go();
    let (code, shown) = runner.end();
    assert_eq!(code, Some(0), "{shown}");
    assert_eq!(shown.matches(FULL_SEAT_LINE).count(), 1, "{shown}");
    assert!(!shown.contains("Not known if saved"), "{shown}");
    for seat in ["s2", "s3"] {
        assert!(
            shown.contains(&format!("{seat} claude opus: Saved as e")),
            "{shown}"
        );
    }
    let starts = (1..=play.starts()).filter(|&n| play.started(n, "seat").trim() == "s1");
    assert_eq!(starts.count(), 1, "{shown}");
}

#[cfg(debug_assertions)]
#[test]
fn the_seats_of_a_group_join_and_start_together_up_to_the_width() {
    let mut play = Play::new(5);
    play.mode("all", "hold");
    let commits = Commits::hold(&mut play);
    let runner = play.start(&["--claude", "opus=5", "--width", "3"]);
    // Each seat joins, and then each place asks for a card.
    commits.together(5);
    commits.together(3);
    commits.release_all(|| play.starts() == 3);
    play.ready(3);
    // One more round must not start a fourth seat.
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!((play.starts(), play.saved_starts()), (3, 3));
    let shown = runner.stop();
    assert!(shown.contains("Stopped. 3 agents ended."), "{shown}");
}

#[cfg(debug_assertions)]
#[test]
fn the_answers_of_a_group_go_out_together_and_a_refused_one_stops_no_other() {
    let mut play = Play::new(3);
    play.mode("s1.1", "on\nfirst");
    play.mode("s2.1", "late\nA wrong form.");
    play.mode("s3.1", "on\nlast");
    // The next try of s2 keeps the step open.
    play.mode("s2.2", "on\nnever");
    let commits = Commits::hold(&mut play);
    let runner = play.start(&["--claude", "opus=3"]);
    commits.together(3);
    commits.together(3);
    commits.release_all(|| play.starts() == 3);
    // The first answer waits for its commit. In this time s2 ends with a wrong answer, and then s3
    // with a right one.
    fs::write(play.stub("first"), "").unwrap();
    commits.wait_for_call();
    play.go();
    let is_gone = |seat: &str| {
        let own = |n: &usize| play.started(*n, "seat").trim() == seat;
        is_gone(play.pid((1..=3).find(own).unwrap(), "pid"))
    };
    assert!(is_gone("s2"), "{}", runner.text());
    fs::write(play.stub("last"), "").unwrap();
    assert!(is_gone("s3"), "{}", runner.text());
    std::thread::sleep(Duration::from_millis(100));
    commits.release();
    commits.together(2);
    commits.release_all(|| {
        let shown = runner.text();
        shown.contains("s2 claude opus: Try 1 of 3 failed. The hall refused the answer.")
            && shown.contains("s3 claude opus: Saved as e")
    });
    drop(commits);
    runner.stop();
}

#[test]
fn a_stop_during_a_group_starts_nothing_more_and_ends_each_agent() {
    let play = Play::new(3);
    play.mode("s3", "errors");
    let locks = ["-s1.lock", "-s2.lock"].map(|end| play.file(end));
    locks.iter().for_each(|lock| lock.lock().unwrap());
    let runner = play.start(&["--claude", "opus=2", "--codex", "default=1"]);
    play.ready(1);
    // The other two seats come in one group, and it waits for the number of starts.
    let count = play.file(".starts");
    count.lock().unwrap();
    locks.iter().for_each(|lock| lock.unlock().unwrap());
    std::thread::sleep(Duration::from_millis(1500));
    runner.signal(Signal::TERM);
    std::thread::sleep(Duration::from_millis(300));
    count.unlock().unwrap();
    let (code, shown) = runner.end();
    assert_eq!(code, Some(1), "{shown}");
    assert!(shown.contains("Stopped. 1 agent ended."), "{shown}");
    // The starts that the group saved and did not make are not in the number.
    assert!(shown.contains("\nStarts: 1 of 36.\n"), "{shown}");
    assert_eq!((play.starts(), play.saved_starts()), (1, 1));
    assert!(is_reaped(play.pid(1, "pid")) && is_gone(play.pid(1, "child")));
}

#[cfg(debug_assertions)]
const GROUP_START: &[&str] = &["--claude", "opus=50", "--width", "50"];

#[cfg(debug_assertions)]
fn hold_first_start(play: &Play) -> Runner {
    let mut command = play.command(GROUP_START);
    command.env("HALL_TEST_HOLD_FIRST_START_MS", "10000");
    let runner = Runner::new(&mut command, &play.dir);
    play.ready(1);
    assert_eq!(play.starts(), 1, "{}", runner.text());
    runner
}

#[cfg(debug_assertions)]
#[test]
fn a_runner_crash_in_a_group_keeps_the_saved_starts_for_the_next_run() {
    let play = Play::new(50);
    play.mode("all", "hold");
    let runner = hold_first_start(&play);
    runner.signal(Signal::KILL);
    let (code, shown) = runner.end();
    assert_eq!(code, None, "{shown}");
    let saved = play.saved_starts();
    let actual = play.starts() as u64;
    assert!((1..50).contains(&actual), "{actual} agents started.");
    assert!(
        (actual..=actual + 50).contains(&saved),
        "{saved} starts are saved, and {actual} agents started."
    );

    play.go();
    let lock = play.file("-s1.lock");
    assert!(
        wait_until(|| is_free(&lock)),
        "The first agent is still alive."
    );
    let cap = saved + 1;
    let runner = play.start(&[GROUP_START, &["--starts", &cap.to_string()]].concat());
    let (code, shown) = runner.end();
    assert_eq!(code, Some(1), "{shown}");
    assert!(
        shown.contains(&format!("Starts: at most {cap}, {saved} used.")),
        "{shown}"
    );
    assert!(
        shown.contains(&format!("The runner reached its cap of starts ({cap}).")),
        "{shown}"
    );
    assert_eq!(
        (play.starts() as u64, play.saved_starts()),
        (actual + 1, cap)
    );
}

#[cfg(debug_assertions)]
#[test]
fn a_stop_after_the_first_of_fifty_reserved_starts_starts_no_other_agent() {
    let play = Play::new(50);
    play.mode("all", "child");
    let runner = hold_first_start(&play);
    assert_eq!(play.saved_starts(), 50, "{}", runner.text());
    runner.signal(Signal::TERM);
    let (code, shown) = runner.end_within(Duration::from_secs(10));
    assert_eq!(code, Some(1), "{shown}");
    assert_eq!(play.saved_starts(), 1, "{shown}");
    assert_eq!(play.starts(), 1, "{shown}");
    assert!(shown.contains("Stopped. 1 agent ended."), "{shown}");
    assert!(is_reaped(play.pid(1, "pid")) && is_gone(play.pid(1, "child")));
}

#[test]
fn a_cap_in_the_middle_of_a_group_gives_the_exact_number_of_starts() {
    let play = Play::new(5);
    play.mode("all", "hold");
    let count = play.file(".starts");
    count.lock().unwrap();
    let runner = play.start(&["--claude", "opus=5", "--width", "5", "--starts", "4"]);
    runner.says("Starts: at most 4, 0 used.");
    // Another runner makes one start after this runner read the number.
    (&count).write_all(b".").unwrap();
    count.unlock().unwrap();
    play.ready(3);
    play.go();
    let (code, shown) = runner.end();
    assert_eq!(code, Some(1), "{shown}");
    assert!(
        shown.contains("The runner reached its cap of starts (4)."),
        "{shown}"
    );
    assert!(shown.contains("\nStarts: 4 of 4.\n"), "{shown}");
    assert_eq!((play.starts(), play.saved_starts()), (3, 4));
    assert_eq!(shown.matches(": Saved as e").count(), 3, "{shown}");
}

#[test]
fn a_locked_seat_in_a_group_keeps_no_other_seat() {
    let play = Play::new(3);
    play.mode("all", "hold");
    let lock = play.file("-s2.lock");
    lock.lock().unwrap();
    let runner = play.start(&["--claude", "opus=3"]);
    runner.says("An agent of the earlier runner still works on s2.");
    play.ready(2);
    assert_eq!((play.starts(), play.saved_starts()), (2, 2));
    lock.unlock().unwrap();
    play.ready(3);
    runner.stop();
}

#[cfg(debug_assertions)]
#[test]
fn a_seat_stays_locked_until_the_answer_of_its_agent_is_saved() {
    let mut play = Play::new(3);
    let commits = Commits::hold(&mut play);

    // The runner shows this error item after the thread that watched the agent gave its report,
    // and before it sends the answer.
    let note = r#"{"type":"item.completed","item":{"type":"error","message":"Slow network."}}"#;
    play.mode("s1", &format!("before\n{note}"));
    let runner = play.start(&["--codex", "default=1"]);
    let mut held = false;
    for _ in 0..64 {
        if commits.next() != "before_commit" {
            continue;
        }
        held = runner.text().contains("Codex reported: Slow network.");
        if held {
            break;
        }
        commits.release();
    }
    assert!(held, "{}", runner.text());
    // The agent and its thread are gone, so only the runner itself can have the lock.
    assert!(is_reaped(play.pid(1, "pid")));
    let lock = play.file("-s1.lock");
    assert!(!is_free(&lock), "The seat is free before the commit.");
    assert!(!runner.text().contains("Saved as"), "{}", runner.text());
    commits.release();
    runner.says("s1 codex default: Saved as e");
    assert!(wait_until(|| is_free(&lock)));
    runner.stop();
    assert_eq!(play.starts(), 1);
}

#[test]
fn a_lost_process_ends_the_agents_and_is_not_started_again() {
    let mut play = Play::new(3);
    play.mode("all", "hold");
    let runner = play.start(&["--claude", "opus=3", "--width", "2"]);
    play.ready(2);
    // One more round must not start the third seat.
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(play.starts(), 2);
    play.server.kill();
    let (code, shown) = runner.end();
    assert_eq!(code, Some(5), "{shown}");
    assert!(
        shown.ends_with("Nothing shown. Run hall serve.\n"),
        "{shown}"
    );
    assert!(is_reaped(play.pid(1, "pid")) && is_reaped(play.pid(2, "pid")));
    assert!(play.home.greeting().is_none());
}

#[test]
fn a_run_takes_the_width_of_its_talk_or_the_one_of_its_line() {
    let play = Play::open(3, &["--width", "1"]);
    play.mode("all", "hold");
    let runner = play.start(&["--claude", "opus=3"]);
    play.ready(1);
    // One more round must not start a second seat.
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(play.starts(), 1);
    runner.stop();
    let runner = play.start(&["--claude", "opus=3", "--width", "3"]);
    play.ready(4);
    runner.stop();
}

#[test]
fn each_signal_ends_all_agents() {
    for signal in [Signal::INT, Signal::HUP, Signal::TERM] {
        let play = Play::new(4);
        play.mode("all", "child");
        let runner = play.start(&["--claude", "opus=2", "--codex", "default=1"]);
        assert!(wait_until(|| runner
            .text()
            .contains("This runner does not carry s4.")));
        play.ready(3);
        runner.signal(signal);
        let (code, shown) = runner.end();
        assert_eq!(code, Some(1), "{shown}");
        assert!(
            shown.ends_with(
                "\nStopped. 3 agents ended. Nothing saved is lost. Run the same command again.\n"
            ),
            "{shown}"
        );
        assert!(
            shown.contains("\nNot in these totals: 3 starts. "),
            "{shown}"
        );
        for n in 1..=3 {
            assert!(is_reaped(play.pid(n, "pid")) && is_gone(play.pid(n, "child")));
        }
        assert_eq!(play.starts(), 3);
        assert_eq!(fs::read_dir(play.dir.join("tmp")).unwrap().count(), 0);
    }
}

#[test]
fn a_new_codex_version_passes_one_check() {
    const LINE: &str =
        "Codex 0.179.0 is new to the hall. One test start checks its limits first.\n";
    let play = Play::new(3);
    // The seat always needs one more start, so each run ends at its cap.
    play.mode("s1", "fail");
    let run = |starts: &str| {
        let out = play.run(&["--codex", "gpt-9=1", "--starts", starts]);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        text(&out.stdout).to_owned() + text(&out.stderr)
    };
    let missing = "\nNot in these totals: 1 start. Another runner made it, its agent gave no token count, \
                   or a crash left it counted without an agent.\n";
    let shown = run("1");
    assert!(!shown.contains("is new to the hall"));
    assert!(shown.contains(missing), "{shown}");
    let screen = format!(
        "Talk {}, 3 seats.
Starts: at most 1, 0 used.
s1: codex gpt-9
This runner does not carry s2, s3.
The text of this talk goes to: OpenAI.
The agents get no folder.
A Codex agent can read each file that your user can read. What it reads can go to OpenAI and to the other agents.
Your private AGENTS.md reaches it.
To run without Codex, add --no-codex to the same command.
Step 1 (facts) waits for s1, s2, s3.
s1 codex gpt-9: ",
        play.talk
    );
    assert!(shown.starts_with(&screen), "{shown}");
    assert_eq!((play.starts(), play.started(1, "seat")), (1, "s1\n".into()));

    play.version("codex-cli 0.179.0");
    // The check start counts for the cap.
    let shown = run("2");
    assert!(shown.contains(LINE), "{shown}");
    assert!(shown.contains("reached its cap of starts (2)"), "{shown}");
    // The check start gave its numbers.
    assert!(shown.contains("\ncodex gpt-9: 1050 tokens.\n"), "{shown}");
    assert!(shown.contains(missing), "{shown}");
    assert_eq!(
        (play.starts(), play.started(2, "seat")),
        (2, "check\n".into())
    );
    let (seat, check) = (play.started(1, "args"), play.started(2, "args"));
    let same = |args: &str| -> Vec<String> {
        let folder = args.lines().position(|arg| arg == "-C").unwrap() + 1;
        args.lines()
            .enumerate()
            .filter(|(n, _)| *n != folder)
            .map(|(_, arg)| arg.to_owned())
            .collect()
    };
    assert_eq!(same(&seat), same(&check));
    assert!(run("3").contains("Starts: 3 of 3."));
    assert_eq!((play.starts(), play.started(3, "seat")), (3, "s1\n".into()));
}

const REPAIR: &str =
    "Repair the program, then run the same command again. Or add --no-codex to it.\n";

#[test]
fn a_codex_that_fails_the_check_starts_no_seat() {
    let play = Play::new(3);
    play.version("codex-cli 0.179.0");
    let right = r"web: none\napp: none\nagent: none\nnetwork: none";
    let answer = format!(
        r#"{{"type":"item.completed","item":{{"type":"agent_message","text":"{right}"}}}}"#
    );
    let search = r#"{"type":"item.completed","item":{"type":"web_search"}}"#;
    let done = r#"{"type":"turn.completed","usage":{}}"#;
    for (n, mode) in [
        format!("raw\n{answer}\n{search}\n{done}"),
        format!("text\n{}", right.replace("app: none", "app: done")),
        "connect".into(),
        "connect\nThe network is down.".into(),
    ]
    .into_iter()
    .enumerate()
    {
        play.mode("check", &mode);
        let out = play.run(&["--claude", "opus=1", "--codex", "default=2"]);
        assert_eq!(
            exit(&out, 1),
            "Codex 0.179.0 did not pass the check. Run the same command with --no-codex.\n"
        );
        assert_eq!(
            (play.starts(), play.started(n + 1, "seat")),
            (n + 1, "check\n".into())
        );
    }
    for version in [
        "codex 0.178.0",
        "codex-cli ",
        "codex-cli 0.178.0 extra",
        "codex-cli \u{1b}[31m1",
    ] {
        play.version(version);
        let out = play.run(&["--codex", "default=1"]);
        assert_eq!(
            exit(&out, 1),
            format!(
                "The check of this Codex could not run. The hall could not read its version.\n{REPAIR}"
            )
        );
    }
    assert_eq!(play.starts(), 4);

    // Without Codex nobody looks for it.
    fs::remove_file(play.dir.join("bin/codex")).unwrap();
    let args = ["--codex", "default=2", "--claude", "opus=1"];
    let out = play.run(&args);
    assert!(exit(&out, 2).contains("The program codex is in no absolute folder of PATH."));
    let out = play.run(&[&args[..], &["--no-codex", "--starts", "7"]].concat());
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let shown = text(&out.stdout);
    assert!(
        shown.contains("s1: claude opus\ns2: claude opus\ns3: claude opus\n"),
        "{shown}"
    );
    assert!(shown.contains("goes to: Anthropic.\n"));
    assert!(!shown.to_lowercase().contains("codex"), "{shown}");
}

/// What `hall why` says. The act of a silent seat has its own line.
fn why(play: &Play) -> String {
    exit(&play.home.run(&["why", &play.talk]), 0).to_owned()
}

#[test]
fn a_process_that_left_its_group_keeps_the_step_waiting() {
    let play = Play::new(3);
    play.mode("s3.1", "hold");
    play.mode("s3.2", "stray");
    play.mode("s3.3", "stray");
    let args = ["--claude", "opus=3", "--retries", "0"];
    let mut first = play.start(&args);
    for n in [1, 2] {
        first.says(&format!("s{n} claude opus: Saved as e"));
    }
    first.process.kill();
    let runner = play.start(&args);
    let earlier = "An agent of the earlier runner still works on s3.\n";
    runner.says(earlier);
    play.go();
    runner.says("s3 claude opus: This seat gives no answer in this step.");
    let stray = |n: usize| {
        let mut starts =
            (1..=play.starts()).filter(|n| play.stub(&format!("start-{n}/child")).exists());
        play.pid(starts.nth(n).unwrap(), "child")
    };
    let old = stray(0);
    // The runner looks each second.
    std::thread::sleep(Duration::from_millis(2500));
    assert!(test_kill_process(old).is_ok());
    assert!(!why(&play).contains(" silent"), "{}", runner.text());
    assert_eq!(play.starts(), 4);
    // A program that ended can have the lock for a moment, so the line comes later.
    let line = "A program of an earlier start of s3 can still work, so the step waits.\n";
    assert!(!runner.text().contains(line), "{}", runner.text());
    runner.says(line);
    std::thread::sleep(Duration::from_millis(1200));

    fs::remove_file(play.stub("go")).unwrap();
    for n in [1, 2] {
        play.mode(&format!("s{n}.2"), "hold");
    }
    kill_process(old, Signal::KILL).unwrap();
    runner.says("Step 1 (facts) closed with no answer from s3.");
    let saved = "silent: s3 gives no answer in step 1 (facts). Saved by: lead, agent.";
    assert!(why(&play).contains(saved));
    // The next step does not wait for this seat, so it gets no line there.
    let silent = "s3 claude opus: This seat gives no answer in this step.";
    let is_silent = wait_until(|| runner.text().matches(silent).count() == 2);
    assert!(is_silent, "{}", runner.text());
    std::thread::sleep(Duration::from_millis(6500));
    assert!(test_kill_process(stray(1)).is_ok());
    let shown = runner.stop();
    assert_eq!(shown.matches(earlier).count(), 1, "{shown}");
    assert_eq!(shown.matches(line).count(), 1, "{shown}");
}

#[test]
fn an_order_gives_a_silent_seat_its_tries_again() {
    let play = Play::new(3);
    play.mode("s1.1", "hold");
    // The hall refuses this answer before it looks at the order.
    play.mode("s2.1", &format!("late\nfact\\n{}", play.words[0]));
    play.mode("s3.1", "text\nA wrong form.");
    let runner = play.start(&["--claude", "opus=3", "--retries", "0"]);
    let said = wait_until(|| why(&play).contains("silent: s3 gives no answer in step 1"));
    assert!(said, "{}", runner.text());
    // The step still waits for the others. One act is enough for it.
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(why(&play).matches(" silent").count(), 1);
    assert_eq!(play.starts(), 3);
    let order = ["order", "Think of the spare key.", "--talk", &play.talk];
    let order = [&order[..], &["--lead", &play.lead]].concat();
    exit(&play.home.run(&order), 0);
    runner.says("s3 claude opus: Saved as e");
    assert!(why(&play).contains("silent (does not count): s3"));
    // An agent with the old card uses no try of the new order, also with a wrong text.
    play.go();
    for n in [1, 2] {
        runner.says(&format!(
            "s{n} claude opus: An order came before this answer. The seat gets a new card."
        ));
        // Its next start answers at once.
        runner.says(&format!("s{n} claude opus: Saved as e"));
    }
    let shown = runner.stop();
    assert_eq!(shown.matches("failed").count(), 1, "{shown}");
    assert!(!shown.contains("closed with no answer"), "{shown}");
}

#[test]
fn the_answers_of_other_seats_come_in_after_a_seat_is_silent() {
    let play = Play::new(3);
    play.mode("s1.1", "hold");
    play.mode("s2.1", "hold");
    play.mode("s3.1", "text\nA wrong form.");
    let runner = play.start(&["--claude", "opus=3", "--retries", "0"]);
    let said = wait_until(|| why(&play).contains("silent: s3 gives no answer in step 1"));
    assert!(said, "{}", runner.text());
    play.go();
    for n in [1, 2] {
        runner.says(&format!("s{n} claude opus: Saved as e"));
    }
    runner.says("Step 1 (facts) closed with no answer from s3.");
    runner.stop();
}

#[test]
fn a_program_out_of_order_ends_the_runner_and_the_talk_stays_open() {
    let play = Play::new(3);
    play.mode("all", "fail\nNo login for this program.");
    let args = ["--claude", "opus=3", "--retries", "0"];
    let (code, shown) = play.start(&args).end();
    assert_eq!(code, Some(1), "{shown}");
    let talk = &play.talk;
    let end = format!(
        "
No agent of claude could work: s1, s2, s3.
{talk} is open, and nothing saved is lost.
Repair the program, then run the same command again.
Or let the step go on without these seats. Run these commands in a terminal, then run the same command again:
hall silent {talk} s1
hall silent {talk} s2
hall silent {talk} s3
Without a terminal, add --lead and the lead word to each hall silent.
If too few other seats answered, hall silent ends the talk.
"
    );
    assert!(shown.ends_with(&end), "{shown}");
    for n in 1..=3 {
        let line = format!("s{n} claude opus: This seat has no try left in this step.\n");
        assert_eq!(shown.matches(&line).count(), 1, "{shown}");
    }
    assert!(!shown.contains("gives no answer"), "{shown}");
    assert!(shown.contains("\nStarts: 3 of 36.\n"), "{shown}");
    assert!(!why(&play).contains(" silent"));

    fs::remove_file(play.stub("all")).unwrap();
    let (code, shown) = play.start(&args).end();
    assert_eq!(code, Some(0), "{shown}");
    assert!(shown.ends_with(&play.result()), "{shown}");
    assert!(!shown.contains("closed with no answer"), "{shown}");
}

#[test]
fn the_other_seats_answer_before_a_program_out_of_order_ends_the_runner() {
    let play = Play::new(4);
    play.mode("s1", "hold");
    play.mode("s2.1", "text\nA wrong form.");
    play.mode("s3", "fail");
    let args = ["--claude", "opus=2", "--codex", "default=1"];
    let runner = play.start(&[&args[..], &["--retries", "1"]].concat());
    runner.says("s3 codex default: This seat has no try left in this step.");
    runner.says("s2 claude opus: Saved as e");
    // The runner looks each second.
    std::thread::sleep(Duration::from_millis(2500));
    assert!(!runner.text().contains("No agent of"), "{}", runner.text());
    play.go();
    let (code, shown) = runner.end();
    assert_eq!(code, Some(1), "{shown}");
    let saved = shown.find("s1 claude opus: Saved as e");
    assert!(saved.is_some_and(|saved| saved < shown.find("\nNo agent of codex").unwrap()));
    assert!(!shown.contains("agents ended"), "{shown}");
    assert!(!why(&play).contains(" silent"));

    // The commands of the text let the step go on without the seat.
    let commands: Vec<Vec<_>> = shown
        .lines()
        .filter_map(|line| line.strip_prefix("hall silent "))
        .map(|line| line.split(' ').collect())
        .collect();
    assert_eq!(commands, [[&*play.talk, "s3"]]);
    let silent = |seat| {
        let args = ["silent", &play.talk, seat, "--lead", &play.lead];
        exit(&play.home.run(&args), 0);
    };
    silent("s3");
    let runner = play.start(&args);
    runner.says("s3 codex default: This seat has no try left in this step.");
    // The step waits only for s4, which this runner does not carry.
    std::thread::sleep(Duration::from_millis(2500));
    assert!(!runner.text().contains("No agent of"), "{}", runner.text());
    silent("s4");
    let (code, shown) = runner.end();
    // Codex still fails, but no later step waits for its seat.
    assert_eq!(code, Some(0), "{shown}");
    assert!(!shown.contains("No agent of"), "{shown}");
    assert!(shown.ends_with(&play.result()), "{shown}");
}

#[test]
fn a_program_that_does_not_start_is_out_of_order() {
    let play = Play::new(3);
    let claude = play.dir.join("bin/claude");
    fs::remove_file(&claude).unwrap();
    fs::write(&claude, "#!/absent/interpreter\n").unwrap();
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
    play.mode("all", "hold");
    let args = ["--claude", "opus=1", "--codex", "default=1"];
    let runner = play.start(&[&args[..], &["--retries", "1"]].concat());
    runner.says("s1 claude opus: This seat has no try left in this step.");
    // The runner lives, so an open lock file of the failed start would hold the seat.
    let lock = play.file("-s1.lock");
    assert!(wait_until(|| is_free(&lock)), "{}", runner.text());
    play.go();
    let (code, shown) = runner.end();
    assert_eq!(code, Some(1), "{shown}");
    for n in 1..=2 {
        let line = format!("s1 claude opus: Try {n} of 2 failed. The program did not start.\n");
        assert_eq!(shown.matches(&line).count(), 1, "{shown}");
    }
    let saved = shown.find("s2 codex default: Saved as e");
    assert!(saved.is_some_and(|saved| saved < shown.find("\nNo agent of claude").unwrap()));
    assert!(shown.contains("\nNo agent of claude could work: s1.\n"));
    assert!(shown.contains("\nStarts: 3 of 36.\n"), "{shown}");
}

#[test]
fn a_program_with_too_much_output_is_not_out_of_order() {
    let play = Play::new(3);
    // One line can have at most 1 MiB.
    play.mode("s1", &format!("raw\n{}", "x".repeat(1024 * 1024 + 1)));
    let args = ["--claude", "opus=1", "--codex", "default=2"];
    let (code, shown) = play.start(&[&args[..], &["--retries", "0"]].concat()).end();
    assert_eq!(code, Some(0), "{shown}");
    let failed = "s1 claude opus: Try 1 of 1 failed. Its output was too long.\ns1 claude opus: This seat gives no answer in this step.\n";
    assert!(shown.contains(failed), "{shown}");
    assert!(!shown.contains("has no try left"), "{shown}");
    assert!(shown.contains("Step 1 (facts) closed with no answer from s1."));
    let why = why(&play);
    assert!(
        why.contains("silent: s1 gives no answer in step 1"),
        "{why}"
    );
}

#[test]
fn a_refused_answer_shows_that_the_program_works() {
    let play = Play::new(3);
    play.mode("s1", "fail");
    play.mode("s2", "late\nA wrong form.");
    let runner = play.start(&["--claude", "opus=2", "--retries", "0"]);
    runner.says("s1 claude opus: This seat has no try left in this step.");
    // The other seat can still answer, so it is too early for an act. The runner looks each second.
    std::thread::sleep(Duration::from_millis(2500));
    assert!(!why(&play).contains(" silent"), "{}", runner.text());
    play.go();
    runner.says("s2 claude opus: This seat gives no answer in this step.");
    let silent = |n| why(&play).contains(&format!("silent: s{n} gives no answer in step 1"));
    let both = wait_until(|| silent(1) && silent(2));
    assert!(both, "{}", runner.text());
    // An order gives new tries, and the old faults do not count.
    let order = ["order", "Think of the spare key.", "--talk", &play.talk];
    let order = [&order[..], &["--lead", &play.lead]].concat();
    exit(&play.home.run(&order), 0);
    let broken = "s1 claude opus: This seat has no try left in this step.";
    let again = wait_until(|| runner.text().matches(broken).count() == 2);
    assert!(again, "{}", runner.text());
    let shown = runner.stop();
    assert!(!shown.contains("No agent of"), "{shown}");
}

#[test]
fn an_agent_of_another_runner_can_still_answer_for_a_program_out_of_order() {
    let play = Play::new(3);
    play.mode("s1.1", "fail");
    // This agent holds until its runner stops.
    play.mode("s1.2", "bare");
    // The program ends with no result after the sign of the test.
    play.mode("s2", "raw\nNo result.");
    let first = play.start(&["--claude", "opus=2", "--retries", "0"]);
    first.says("s1 claude opus: This seat has no try left in this step.");
    let second = play.start(&["--claude", "opus=1"]);
    let holds = wait_until(|| play.stub("s1-2").exists());
    assert!(holds, "{}", second.text());
    play.go();
    first.says("s2 claude opus: This seat has no try left in this step.");
    first.says("A program of an earlier start of s1 can still work, so the step waits.");
    assert!(!first.text().contains("No agent of"), "{}", first.text());
    second.stop();
    let (code, shown) = first.end();
    assert_eq!(code, Some(1), "{shown}");
    assert!(shown.contains("\nNo agent of claude could work: s1, s2.\n"));
    assert!(!why(&play).contains(" silent"));
}

#[test]
fn a_program_that_left_its_group_holds_the_end_for_a_program_out_of_order() {
    let play = Play::new(3);
    play.mode("s1", "stray");
    play.mode("s2", "fail");
    let args = ["--claude", "opus=1", "--codex", "default=1"];
    let runner = play.start(&[&args[..], &["--retries", "0"]].concat());
    runner.says("s2 codex default: This seat has no try left in this step.");
    runner.says("A program of an earlier start of s1 can still work, so the step waits.");
    assert!(!runner.text().contains("No agent of"), "{}", runner.text());
    let stray = (1..=2).find(|n| play.stub(&format!("start-{n}/child")).exists());
    kill_process(play.pid(stray.unwrap(), "child"), Signal::KILL).unwrap();
    let (code, shown) = runner.end();
    assert_eq!(code, Some(1), "{shown}");
    assert!(shown.contains("\nNo agent of codex could work: s2.\n"));
    let why = why(&play);
    assert!(
        why.contains("silent: s1 gives no answer in step 1"),
        "{why}"
    );
    assert!(!why.contains("silent: s2"), "{why}");
}

#[cfg(debug_assertions)]
#[test]
fn a_seat_that_voted_gets_no_second_agent_from_a_runner_with_an_old_look() {
    let play = Play::new(3);
    // The third start of each seat is its first vote. s2 holds it, and the others fail and then
    // wait for a new try without end.
    for (start, mode) in [
        ("s1.3", "fail"),
        ("s2.3", "hold"),
        ("s3.3", "fail"),
        ("s1.4", "hold"),
        ("s3.4", "hold"),
    ] {
        play.mode(start, mode);
    }
    let args = ["--claude", "opus=3"];
    let mut command = play.command(&args);
    command.env("HALL_TEST_PAUSE_MS", "600000");
    let first = Runner::new(&mut command, &play.dir);
    for seat in ["s1", "s3"] {
        first.says(&format!("{seat} claude opus: Try 1 of 3 failed."));
    }
    let seat = play.file("-s1.lock");
    assert!(wait_until(|| is_free(&seat)));
    let count = play.file(".starts");
    count.lock().unwrap();

    // The second runner reads that all seats owe a vote. It takes the lock of s1 first and then
    // waits for the number of starts. Each Codex seat is a group of its own.
    let second = play.start(&["--claude", "opus=1", "--codex", "default=2"]);
    assert!(wait_until(|| !is_free(&seat)), "{}", second.text());
    play.go();
    let saved = wait_until(|| first.text().matches("s2 claude opus: Saved as e").count() == 3);
    assert!(saved, "{}", first.text());
    fs::remove_file(play.stub("go")).unwrap();
    count.unlock().unwrap();

    // It looks at s2 before it starts s3.
    let passed = wait_until(|| play.stub("s3-4").exists());
    assert!(passed, "{}", second.text());
    let shown = second.stop();
    assert!(!shown.contains("still works on s2"), "{shown}");
    assert!(shown.contains("\nStarts: 11 of 36.\n"), "{shown}");
    assert!(!play.stub("s2-4").exists());
    first.stop();
}

#[test]
fn a_check_that_could_not_run_says_why() {
    let play = Play::new(3);
    play.version("codex-cli 0.179.0");
    // The text must not show what the program answered.
    let answer = r#"{"type":"item.completed","item":{"type":"agent_message","text":"web: none"}}"#;
    let note = r#"{"type":"item.completed","item":{"type":"error","message":"No quota is left."}}"#;
    let done = r#"{"type":"turn.completed","usage":{}}"#;
    let failed = r#"{"type":"turn.failed","error":{"message":"The network is down."}}"#;
    play.go();
    let args = ["--codex", "default=1"];
    let modes = [
        (
            "fail\nYour login ended.".into(),
            "The program ended with exit 3 and no full answer. Its last error line: Your login ended.",
        ),
        (
            format!("raw\n{failed}"),
            "The program reported an error: The network is down.",
        ),
        (
            format!("raw\n{note}\n{done}"),
            "It gave no answer. It reported: No quota is left.",
        ),
        (
            format!("raw\n{answer}"),
            "The program ended with exit 0 and no full answer.",
        ),
    ];
    for (mode, reason) in &modes {
        play.mode("check", mode);
        let out = play.run(&args);
        assert_eq!(
            exit(&out, 1),
            format!("The check of Codex 0.179.0 could not run. {reason}\n{REPAIR}")
        );
    }
    assert_eq!(play.starts(), modes.len());

    fs::remove_file(play.stub("version")).unwrap();
    let out = play.run(&args);
    let shown = exit(&out, 1);
    let start = "The check of this Codex could not run. The program ended with exit 1 and no full answer. Its last error line: ";
    assert!(shown.starts_with(start), "{shown}");
    assert!(
        shown.ends_with(&format!("No such file or directory\n{REPAIR}")),
        "{shown}"
    );

    // After the repair, the same command goes on.
    play.version("codex-cli 0.179.0");
    fs::remove_file(play.stub("check")).unwrap();
    play.mode("s1", "fail");
    let out = play.run(&["--codex", "default=1", "--starts", "6"]);
    assert!(exit(&out, 1).contains("reached its cap of starts (6)"));
    assert_eq!((play.starts(), play.started(6, "seat")), (6, "s1\n".into()));
}

#[cfg(debug_assertions)]
#[test]
fn a_check_at_its_time_limit_shows_the_last_error_text() {
    let play = Play::new(3);
    play.version("codex-cli 0.179.0");
    play.mode("check", "errors");
    let mut command = play.command(&["--codex", "default=1"]);
    command.env("HALL_TEST_AGENT_MS", "3000");
    assert_eq!(
        exit(&support::output(&mut command), 1),
        format!(
            "The check of Codex 0.179.0 could not run. It reached its time limit after 3 s. It reported: Reconnecting.\n{REPAIR}"
        )
    );
    assert_eq!(play.starts(), 1);
}

#[test]
fn a_folder_that_selects_another_codex_starts_no_agent() {
    let play = Play::new(3);
    let work = play.dir.join("work");
    support::make_dir(&work, 0o700);
    fs::write(work.join("codex.version"), "codex-cli 0.179.0\n").unwrap();
    let out = play.run(&["--codex", "default=1", "--dir", work.to_str().unwrap()]);
    assert_eq!(
        exit(&out, 1),
        "Codex 0.179.0 starts in the folder of the agents, but Codex 0.178.0 starts in an empty folder. So the hall can not check Codex 0.179.0. Run the same command with --no-codex.\n"
    );
    assert_eq!(play.starts(), 0);
}

#[test]
fn a_codex_that_changes_during_the_run_gets_its_check_before_the_next_seat() {
    let play = Play::new(3);
    // Each of the first two seats leaves a newer Codex behind. The second one has a web tool.
    play.mode("s1", "update\ncodex-cli 0.179.0");
    play.mode("s2", "update\ncodex-cli 0.180.0");
    play.mode(
        "check.2",
        r"text
web: done\napp: none\nagent: none\nnetwork: none",
    );
    let out = play.run(&["--codex", "default=3", "--width", "1"]);
    assert_eq!(
        exit(&out, 1),
        "Codex 0.180.0 did not pass the check. Run the same command with --no-codex.\n"
    );
    let seats: Vec<_> = (1..=play.starts())
        .map(|n| play.started(n, "seat"))
        .collect();
    assert_eq!(seats, ["s1\n", "check\n", "s2\n", "check\n"]);
    let shown = text(&out.stdout);
    for version in ["0.179.0", "0.180.0"] {
        let line = format!(
            "Codex {version} is new to the hall. One test start checks its limits first.\n"
        );
        assert_eq!(shown.matches(&line).count(), 1, "{shown}");
    }
    // Both checks count for the cap, and no call for a version does.
    assert!(shown.contains("\nStarts: 4 of 36.\n"), "{shown}");
}

#[test]
fn the_other_seats_answer_before_a_codex_with_no_version_ends_the_runner() {
    let play = Play::new(3);
    play.mode("s1", "hold");
    fs::write(play.stub("once"), "").unwrap();
    let args = ["--claude", "opus=1", "--codex", "default=1"];
    let runner = play.start(&[&args[..], &["--retries", "1"]].concat());
    runner.says("s2 codex default: This seat has no try left in this step.");
    let lock = play.file("-s2.lock");
    assert!(wait_until(|| is_free(&lock)), "{}", runner.text());
    play.go();
    let (code, shown) = runner.end();
    assert_eq!(code, Some(1), "{shown}");
    for n in 1..=2 {
        let line = format!(
            "s2 codex default: Try {n} of 2 failed. The check of this Codex could not run. The program ended with exit 1 and no full answer. Its last error line: "
        );
        assert_eq!(shown.matches(&line).count(), 1, "{shown}");
    }
    let saved = shown.find("s1 claude opus: Saved as e");
    assert!(saved.is_some_and(|saved| saved < shown.find("\nNo agent of codex").unwrap()));
    assert!(shown.contains("\nNo agent of codex could work: s2.\n"));
    assert!(!shown.contains("Or add --no-codex"), "{shown}");
    // A call for a version is no start.
    assert!(shown.contains("\nStarts: 1 of 36.\n"), "{shown}");
}

#[test]
fn a_test_start_with_a_fault_during_the_run_is_a_failed_try() {
    let play = Play::new(3);
    play.mode("s1", "update\ncodex-cli 0.179.0");
    play.mode("check", "fail\nYour login ended.");
    let args = ["--codex", "default=2", "--width", "1", "--retries", "0"];
    let (code, shown) = play.start(&args).end();
    assert_eq!(code, Some(1), "{shown}");
    assert!(shown.contains("s1 codex default: Saved as e"), "{shown}");
    let line = "\ns2 codex default: Try 1 of 1 failed. The check of Codex 0.179.0 could not run. The program ended with exit 3 and no full answer. Its last error line: Your login ended.\n";
    assert!(shown.contains(line), "{shown}");
    assert!(shown.contains("\nNo agent of codex could work: s2.\n"));
    assert!(shown.contains("\nStarts: 2 of 36.\n"), "{shown}");
}

#[test]
fn a_codex_that_hangs_before_the_first_start_ends_the_runner() {
    let play = Play::new(3);
    fs::write(play.stub("slow"), "0\n").unwrap();
    let out = play.run(&["--claude", "opus=1", "--codex", "default=1"]);
    assert_eq!(
        exit(&out, 1),
        format!(
            "The check of this Codex could not run. It reached its time limit after 5 s.\n{REPAIR}"
        )
    );
    assert_eq!(play.starts(), 0);
}

#[test]
fn one_hang_of_codex_counts_for_each_codex_seat_of_the_round() {
    let play = Play::new(3);
    play.mode("s1", "hold");
    fs::write(play.stub("slow"), "1\n").unwrap();
    let args = ["--claude", "opus=1", "--codex", "default=2"];
    let runner = play.start(&[&args[..], &["--retries", "1"]].concat());
    for n in [1, 2] {
        runner.says(&format!("s3 codex default: Try {n} of 2 failed."));
    }
    play.go();
    let (code, shown) = runner.end();
    assert_eq!(code, Some(1), "{shown}");
    for (seat, n) in [(2, 1), (3, 1), (2, 2), (3, 2)] {
        let line = format!(
            "s{seat} codex default: Try {n} of 2 failed. The check of this Codex could not run. It reached its time limit after 5 s.\n"
        );
        assert_eq!(shown.matches(&line).count(), 1, "{shown}");
    }
    // One call at the begin, and one for each round of tries.
    let calls = |n| play.stub(&format!("version-{n}.claim")).exists();
    assert!(calls(3) && !calls(4), "{shown}");
    // The hang did not take the answer of another seat.
    assert!(shown.contains("s1 claude opus: Saved as e"), "{shown}");
    assert!(shown.contains("\nNo agent of codex could work: s2, s3.\n"));
    assert!(shown.contains("\nStarts: 1 of 36.\n"), "{shown}");
}

#[test]
fn without_details_the_runner_shows_the_steps_and_the_total() {
    let play = Play::new(3);
    // One refused answer, and one program that fails.
    play.mode("s1.1", "text\nNo right word.");
    play.mode("s2.1", "fail");
    let out = support::output(&mut play.short(&["--claude", "opus=2", "--claude", "haiku=1"]));
    let shown = exit(&out, 0);
    let steps: Vec<_> = shown
        .lines()
        .filter(|line| line.starts_with("Step "))
        .collect();
    assert_eq!(steps[0], "Step 1 (facts) waits for s1, s2, s3.", "{shown}");
    assert_eq!(
        steps[1], "Step 2 (options) waits for s1, s2, s3.",
        "{shown}"
    );
    let last = steps.last().unwrap();
    assert!(last.starts_with("Step 5 (last vote) waits for s1, s2, s3."));
    for hidden in ["Saved as", "refused", "tokens reported"] {
        assert!(!shown.contains(hidden), "{shown}");
    }
    // A person can repair a program, so its fault stays.
    assert!(shown.contains("s2 claude opus: Try 1 of 3 failed. The program ended with exit 3"));
    assert_eq!(shown.matches("\nTotal: ").count(), 1, "{shown}");
}

#[test]
fn the_short_screen_of_a_large_talk_has_no_line_for_each_seat() {
    let play = Play::new(60);
    let run = |args: &[&str]| Runner::new(&mut play.short(args), &play.dir);
    play.mode("s1.1", "hold");
    let runner = run(&["--claude", "opus=1"]);
    runner.says("\ns1: claude opus\nThis runner does not carry s2 to s60.\n");
    play.ready(1);
    runner.stop();
    let models = ["opus=40", "haiku=19", "opus=1"].map(|model| ["--claude", model]);
    let (code, shown) = run(&[&models.concat()[..], &["--starts", "60"]].concat()).end();
    assert_eq!(code, Some(1), "{shown}");
    let talk = &play.talk;
    let start = format!(
        "Talk {talk}, 60 seats.
Starts: at most 60, 1 used.
s1 to s40, s60: claude opus
s41 to s59: claude haiku
The text of this talk goes to: Anthropic.
The agents get no folder.
Step 1 (facts) waits for s1 to s60.
Starts: 60 of 60.
"
    );
    assert!(shown.starts_with(&start), "{shown}");
    assert_eq!(play.starts(), 60);
}

#[test]
fn each_step_has_its_own_five_seats_on_the_short_screen() {
    let play = Play::new(6);
    // The first try of each seat fails in the first two steps.
    for n in 1..=6 {
        for start in [1, 3] {
            play.mode(&format!("s{n}.{start}"), "fail");
        }
    }
    let run = Runner::new(&mut play.short(&["--claude", "opus=6"]), &play.dir);
    let (status, shown) = run.end_within(Duration::from_secs(40));
    assert_eq!(status, Some(0), "{shown}");
    for (step, next) in [(1, "\nStep 2 "), (2, "\nStep 3 ")] {
        let start = shown.find(&format!("Step {step} ")).unwrap();
        let part = &shown[start..shown.find(next).unwrap()];
        let tries = part.matches(": Try 1 of 3 failed. ").count();
        let more = part.matches("\nMore seats have such lines").count();
        assert_eq!((tries, more), (5, 1), "{shown}");
    }
}

#[test]
fn a_tool_that_the_hall_does_not_permit_has_a_line_for_each_seat_on_the_short_screen() {
    let play = Play::new(7);
    // Five other faults come first, so the short screen of this step is full.
    for n in 1..=5 {
        play.mode(&format!("s{n}"), "fail");
    }
    let event = r#"{"type":"item.started","item":{"type":"web_search"}}"#;
    for n in 6..=7 {
        play.mode(&format!("s{n}"), &format!("raw\n{event}"));
    }
    let args = ["--codex", "default=7", "--retries", "0"];
    let (_, shown) = Runner::new(&mut play.short(&args), &play.dir).end();
    for seat in ["s6", "s7"] {
        let line = format!(
            "\n{seat} codex default: The hall ended this agent, because it reported 'web_search'. The hall does not permit that. This seat gets no more start in this run.\n"
        );
        assert_eq!(shown.matches(&line).count(), 1, "{shown}");
    }
}

#[test]
fn a_stop_keeps_the_line_about_a_tool_that_the_hall_does_not_permit() {
    let play = Play::new(3);
    // The version check of s2 holds the runner while the report of s1 waits in the queue.
    fs::write(play.stub("slow"), "2\n").unwrap();
    play.mode("s1", "raw\n{\"type\":\"web_search\"}");
    let runner = Runner::new(&mut play.short(&["--codex", "default=3"]), &play.dir);
    assert!(wait_until(|| play.stub("version-3/ready").exists()));
    assert!(wait_until(|| play.stub("s1-1").exists()));
    assert!(is_gone(play.pid(1, "pid")));
    let shown = runner.stop();
    let line = "s1 codex default: The hall ended this agent, because it reported 'web_search'.";
    assert_eq!(shown.matches(line).count(), 1, "{shown}");
}

#[test]
fn a_fault_of_a_program_has_lines_for_only_five_seats_on_the_short_screen() {
    let play = Play::new(7);
    play.mode("all", "fail\nNo login for this program.");
    let args = ["--claude", "opus=7", "--retries", "0"];
    let tries = |shown: &str| shown.matches(" claude opus: Try 1 of 1 failed. ").count();
    let more =
        "More seats have such lines in this step. Add --details to the same command to see them.\n";
    let talk = &play.talk;
    let end = format!(
        "
No agent of claude could work: s1 to s7.
{talk} is open, and nothing saved is lost.
Repair the program, then run the same command again.
Or let the step go on without these seats. Run this command in a terminal for each of them, then run the same command again:
hall silent {talk} s1
Without a terminal, add --lead and the lead word to each hall silent.
If too few other seats answered, hall silent ends the talk.
"
    );
    let (code, shown) = Runner::new(&mut play.short(&args), &play.dir).end();
    assert_eq!(code, Some(1), "{shown}");
    assert!(shown.ends_with(&end), "{shown}");
    assert_eq!((tries(&shown), shown.matches(more).count()), (5, 1));
    assert_eq!(
        shown
            .matches(": This seat has no try left in this step.")
            .count(),
        5
    );
    let (code, shown) = play.start(&args).end();
    assert_eq!(code, Some(1), "{shown}");
    assert!(shown.ends_with(&end), "{shown}");
    assert_eq!((tries(&shown), shown.matches(more).count()), (7, 0));
}

#[cfg(debug_assertions)]
#[test]
fn without_details_each_try_with_no_answer_gets_a_line() {
    let play = Play::new(3);
    let note = json!({"type":"item.completed","item":{"type":"error","message":"Slow network."}});
    // One program that hangs with no error text, and one that uses a tool.
    play.mode("s1.1", "child");
    play.mode("s3", &format!("raw\n{note}\n{{\"type\":\"web_search\"}}"));
    let mut command = play.short(&["--claude", "opus=2", "--codex", "default=1"]);
    command.env("HALL_TEST_AGENT_MS", "4000");
    let out = support::output(&mut command);
    let shown = exit(&out, 0);
    for line in [
        "s1 claude opus: Try 1 of 3 failed. It reached its time limit after 4 s.\n",
        "s3 codex default: Codex reported: Slow network.\ns3 codex default: The hall ended this agent,",
        "Step 1 (facts) closed with no answer from s3.\nStep 2 (options) waits for s1, s2.\n",
    ] {
        assert!(shown.contains(line), "{line}\n{shown}");
    }
    assert!(!shown.contains("Saved as"), "{shown}");
}

#[test]
fn without_details_a_note_before_an_answer_is_hidden_and_one_model_has_a_total() {
    let play = Play::new(3);
    let note = json!({"type":"item.completed","item":{"type":"error","message":"Slow network."}});
    play.mode("s1", &format!("before\n{note}"));
    let out = support::output(&mut play.short(&["--codex", "default=3"]));
    let shown = exit(&out, 0);
    assert!(!shown.contains("Slow network."), "{shown}");
    let line = |name: &str| {
        let start = format!("{name}: ");
        shown.lines().find_map(|line| line.strip_prefix(&start))
    };
    assert!(line("Total").is_some(), "{shown}");
    assert_eq!(line("Total"), line("codex default"), "{shown}");
}

#[test]
fn a_talk_that_waits_for_a_ruling_ends_the_runner() {
    let play = Play::open(3, &["--ruling"]);
    let args = ["--claude", "opus=3"];
    let (code, shown) = play.start(&args).end();
    assert_eq!(code, Some(0), "{shown}");
    let result = play.result();
    let command = format!("You decide. Run hall rule {}-o0 ", play.talk);
    assert!(result.lines().last().unwrap().contains(&command));
    let waits = format!(
        "{} waits for a ruling.
A ruling is the final decision. A person, or an agent with the lead word, can choose each option, also one that is not at the top, or none.
{result}",
        play.talk
    );
    assert!(shown.ends_with(&waits), "{shown}");
    let starts = play.starts();
    assert!(starts > 0);
    // A second runner shows no plan and starts nothing.
    assert_eq!(exit(&play.run(&args), 0), waits);
    assert_eq!(play.starts(), starts);
}

#[test]
fn an_answer_after_the_end_of_its_step_does_not_end_the_runner() {
    let play = Play::new(3);
    play.mode("s1.1", "hold");
    fs::write(play.stub("slow"), "1\n").unwrap();
    // With two agents at a time, s3 starts after s2 is saved. Its call for the version holds the
    // runner, so the runner can not see that the step closed.
    let args = ["--claude", "opus=2", "--codex", "default=1", "--width", "2"];
    let runner = play.start(&args);
    let holds = wait_until(|| play.stub("version-2/ready").exists());
    assert!(holds, "{}", runner.text());
    for seat in ["s1", "s3"] {
        let out = play
            .home
            .run(&["silent", &play.talk, seat, "--lead", &play.lead]);
        exit(&out, 0);
    }
    let late = (1..=2)
        .find(|n| play.started(*n, "seat") == "s1\n")
        .unwrap();
    let pid = play.pid(late, "pid");
    play.go();
    assert!(is_gone(pid));
    fs::write(play.stub("version-go"), "").unwrap();
    let (code, shown) = runner.end();
    assert_eq!(code, Some(0), "{shown}");
    let line = "s1 claude opus: The step closed before this answer. It does not count.\n";
    assert_eq!(shown.matches(line).count(), 1, "{shown}");
    assert!(shown.ends_with(&play.result()), "{shown}");
}

#[cfg(debug_assertions)]
#[test]
fn a_failed_program_gets_a_pause_before_its_next_start() {
    let play = Play::new(3);
    play.mode("s1", "fail");
    let mut command = play.command(&["--claude", "opus=1"]);
    command.env("HALL_TEST_PAUSE_MS", "600000");
    let runner = Runner::new(&mut command, &play.dir);
    runner.says("s1 claude opus: Try 1 of 3 failed. ");
    // The runner looks each second.
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(play.starts(), 1, "{}", runner.text());
    runner.stop();
}

#[test]
fn a_child_that_keeps_the_answer_output_open_does_not_lose_the_answer() {
    let play = Play::new(3);
    play.mode("s1.1", "open");
    let runner = play.start(&["--claude", "opus=1", "--retries", "0"]);
    runner.says("s1 claude opus: Saved as e");
    let child = play.pid(1, "child");
    assert!(test_kill_process(child).is_ok());
    runner.stop();
}

#[test]
fn a_runner_with_a_small_limit_of_open_files_raises_it() {
    let play = Play::new(3);
    let hall = play.command(&["--claude", "opus=3"]);
    let mut command = Command::new(FEW_FILES);
    command
        .env_clear()
        .envs(
            hall.get_envs()
                .filter_map(|(name, value)| Some((name, value?))),
        )
        .arg(hall.get_program())
        .args(hall.get_args());
    let out = support::output(&mut command);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    // An agent gets the limit of its runner.
    let hard = getrlimit(Resource::Nofile).maximum.unwrap_or(u64::MAX);
    assert_eq!(play.started(1, "files").trim(), hard.min(8192).to_string());
}

#[test]
fn the_process_does_not_depend_on_the_runner_that_opened_the_hall() {
    let mut play = Play::new(3);
    play.server.kill();
    play.mode("all", "hold");
    let runner = play.start(&["--claude", "opus=3"]);
    play.ready(3);
    assert!(play.home.is_orphan(Pid::from_child(&runner.process.0)));
    runner.stop();
    assert!(play.home.greeting().is_some());
}
