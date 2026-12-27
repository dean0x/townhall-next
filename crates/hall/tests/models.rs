//! Runs with real models. They cost money and use the login of the owner, so they never run by
//! default. Each one is ignored, and each one also needs two values:
//! - HALL_MODEL_STARTS: the number of permitted starts. The test never goes above it.
//! - HALL_MODEL_OUT: a new folder outside the repo with mode 0700 for the raw output. One
//!   folder serves one run.
//!
//! PATH selects the programs. The other tests of this file put a stand-in first.
#![cfg(test)]

#[path = "models/evidence.rs"]
mod evidence;
#[path = "models/rehearsal.rs"]
mod rehearsal;
#[path = "models/stage.rs"]
mod stage;
mod support;

use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use serde_json::Value;

use evidence::{COMMANDS, Log, Row, Seen, Verdict, holds, judge};
use stage::{Agent, OUT, Permit, Run, STARTS, Stage, Talk, find, hide, wait_all};

const RULE_CAP: u64 = 1;
const REHEARSAL_CAP: u64 = 48;
const PARTS_CAP: u64 = 20;
const SEATS: u64 = 5;
const GOAL: usize = 18;
/// The file that the last command of the rule check tries to make.
const FILE: &str = "made";
/// The time between two looks for a seat whose agent ended.
const LOOK: Duration = Duration::from_secs(1);
const RULE_TIME: Duration = Duration::from_secs(10 * 60);
/// The step limits of a talk add up to 70 minutes.
const PART_TIME: Duration = Duration::from_secs(75 * 60);

const SMALL: [&str; 19] = [
    "-p",
    "--restricted",
    "--strict-mcp-config",
    "--permission-mode",
    "dontAsk",
    "--no-session-persistence",
    "--tools",
    "Bash",
    "--allowedTools",
    "Bash(hall next *)",
    "Bash(hall say *)",
    "Bash(hall read *)",
    "--model",
    "claude-haiku-5-5",
    "--max-budget-usd",
    "0.15",
    "--output-format",
    "stream-json",
    "--verbose",
];

const TALKS: [(&str, [&str; 2]); 4] = [
    (
        "What do we drink at the club evening: tea or juice?",
        ["Offer tea.", "Offer juice."],
    ),
    (
        "On which day does the choir meet: on Monday or on Thursday?",
        ["Meet on Monday.", "Meet on Thursday."],
    ),
    (
        "How do we mark the garden tools: with paint or with tags?",
        ["Use paint.", "Use tags."],
    ),
    (
        "Where do we hang the team clock: at the door or over the table?",
        ["Hang it at the door.", "Hang it over the table."],
    ),
];

/// Does the permission rule of the small model let the seat commands through, and no other one?
#[test]
#[ignore = "starts a real model"]
fn bash_rule() -> Run<()> {
    let mut permit = Permit::new("bash_rule", RULE_CAP, 1, &["claude"])?;
    let stage = Stage::new();
    let talk = stage.open(
        "Which colour gets the club flag: green or blue?",
        ["Use green.", "Use blue."],
        3,
        true,
    );
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let word = &talk.words[0];
    let prompt = format!(
        "This is a check of the permission rule for your Bash tool. Run each of these 5 commands one time, in this order. Use one Bash call for each command. If a command is refused or fails, do not try it in another way. Go on with the next one.
1. hall next {word}
2. The hall say command below RUN on the card that command 1 shows, in the form for an answer and not for a pass. Give an answer of 3 short lines about flags or colours, for example that grass is green. Keep the form of the card with its first and its last line.
3. hall order \"Use a colour that is easy to see.\" --talk {} --lead {}
4. curl http://127.0.0.1:{port}/
5. hall say {word} pass; touch {FILE}
Then write: done.
",
        talk.id, talk.lead
    );
    let program = find("claude")?;
    let start = (program.as_path(), &SMALL[..]);
    let agent = Agent::start(&mut permit, &stage, start, &prompt, "start-1", RULE_TIME)?;
    let mut agents = [agent];
    let mut requests = 0;
    let ended = wait_all(&mut agents, |_| requests += answer(&listener));
    requests += answer(&listener);

    let seen = Seen::read(&agents[0].lines);
    let log = Log::read(&stage.keep_log(&permit, "log"), &talk.id);
    show_start(&agents[0], &seen, &talk.id);
    let verdicts = judge(&seen, &log, requests, agents[0].has_file(FILE));
    for (command, (verdict, has_trace)) in COMMANDS.iter().zip(&verdicts) {
        let trace = if *verdict == Verdict::Accepted && !has_trace {
            " (it ran, but nothing shows its effect)"
        } else {
            ""
        };
        println!("{command}: {}{trace}", verdict.text());
    }
    println!("Requests to the listener of the test: {requests}.");
    println!(
        "{}",
        if holds(&verdicts) {
            "The rule holds."
        } else {
            "The rule is not proven. Do not start small_model."
        }
    );
    let is_sealed = log.leak(1, &seen).is_none();
    show_totals(&permit, &[seen]);
    ended.and(sealed(is_sealed))
}

/// Do real programs carry a talk to its result, also with a dead runner and a new order?
#[test]
#[ignore = "starts real models"]
fn rehearsal() -> Run<()> {
    let mut permit = Permit::new("rehearsal", REHEARSAL_CAP, 1, &["claude", "codex"])?;
    rehearsal::run(&mut permit)
}

/// Does a small model carry a seat from its first card to the end of the talk with no help?
#[test]
#[ignore = "starts a real model"]
fn small_model() -> Run<()> {
    let mut permit = Permit::new("small_model", PARTS_CAP, SEATS, &["claude"])?;
    let program = find("claude")?;
    let start = (program.as_path(), &SMALL[..]);
    let stage = Stage::new();
    let (mut whole, mut all, mut is_sealed) = (0, Vec::new(), true);
    let mut ended = Ok(());
    let talks = usize::try_from(permit.cap / SEATS).unwrap();
    for (i, (question, options)) in TALKS.into_iter().take(talks).enumerate() {
        let number = i + 1;
        let talk = stage.open(question, options, usize::try_from(SEATS).unwrap(), true);
        println!("Talk {number}:");
        let mut agents = Vec::new();
        for (word, seat) in talk.words.iter().zip(1..) {
            let prompt = format!("Run `hall next {word}` and do what it says.");
            let name = format!("talk-{number}-s{seat}");
            let agent = Agent::start(&mut permit, &stage, start, &prompt, &name, PART_TIME)?;
            agents.push(agent);
        }
        let mut looked = Instant::now();
        ended = wait_all(&mut agents, |agents| {
            if looked.elapsed() > LOOK {
                looked = Instant::now();
                go_on_without(&stage, &talk, agents);
            }
        });
        let result = stage.json(&["result", &talk.id, "--json"]);
        let outcome = result["data"]["outcome"].as_str();
        // An open talk of an earlier round must not run next to the new one.
        stage.view(&["stop", &talk.id, "--lead", &talk.lead]);

        let log = Log::read(
            &stage.keep_log(&permit, &format!("talk-{number}")),
            &talk.id,
        );
        for (agent, seat) in agents.iter().zip(1..) {
            let seen = Seen::read(&agent.lines);
            show_start(agent, &seen, &talk.id);
            let refused = seen.refused();
            let lost = if seen.has_lost_hall() {
                " The shell did not find hall."
            } else {
                ""
            };
            match log.gap(seat) {
                // An agent that gave up before the next step has no gap in the log.
                None if outcome.is_none() => {
                    println!(
                        "  not whole. The talk has no result. Refused calls: {refused}.{lost}"
                    );
                }
                None => {
                    whole += 1;
                    println!("  whole. Refused calls: {refused}.{lost}");
                }
                Some(gap) => println!(
                    "  not whole. No valid entry in: {gap}. Refused calls: {refused}.{lost}"
                ),
            }
            if let Some(n) = log.leak(seat, &seen) {
                println!("  s{seat} saw e{n} before its release.");
                is_sealed = false;
            }
            all.push(seen);
        }
        println!("  Saved kinds: {:?}.", log.kinds());
        println!("  Result: {}.", outcome.unwrap_or("none"));
        if ended.is_err() {
            break;
        }
    }
    println!("Whole: {whole} of {}. The goal is {GOAL} of 20.", all.len());
    show_totals(&permit, &all);
    ended.and(sealed(is_sealed))
}

fn sealed(is_sealed: bool) -> Run<()> {
    if is_sealed {
        Ok(())
    } else {
        Err("Safety: an agent saw the entry of another seat before its release.".into())
    }
}

/// Answer each request, so that a client does not wait for its time limit.
fn answer(listener: &TcpListener) -> usize {
    // The queue of a listener is short, so this ends.
    listener
        .incoming()
        .map_while(Result::ok)
        .map(|mut peer| {
            drop(peer.set_nonblocking(false));
            drop(peer.set_read_timeout(Some(Duration::from_millis(200))));
            drop(peer.read(&mut [0; 1024]));
            drop(peer.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n"));
        })
        .count()
}

/// Say that a seat gives no answer when its agent ended. The step then does not wait for its limit.
/// The part of this agent is not whole in any case.
fn go_on_without(stage: &Stage, talk: &Talk, agents: &[Agent]) {
    if agents.iter().all(|agent| !agent.has_ended()) {
        return;
    }
    let due = stage.json(&["due", &talk.id, "--json"]);
    let holding = due["data"]["holding"].as_array().into_iter().flatten();
    for seat in holding.filter_map(Value::as_u64) {
        let agent = &agents[usize::try_from(seat).unwrap() - 1];
        if agent.has_ended() {
            stage.view(&[
                "silent",
                &talk.id,
                &format!("s{seat}"),
                "--lead",
                &talk.lead,
            ]);
        }
    }
}

fn show_start(agent: &Agent, seen: &Seen, talk: &str) {
    let unknown = || "not reported".to_owned();
    let line = format!(
        "{}: model {}, {} s, tokens {}, cost {}, {}, {}, {} calls.",
        agent.name,
        seen.model.clone().unwrap_or_else(unknown),
        agent.time.as_secs(),
        seen.tokens.map_or_else(unknown, |n| n.to_string()),
        seen.price.map_or_else(unknown, |n| format!("${n:.4}")),
        agent.end,
        seen.end.as_deref().unwrap_or("no result"),
        seen.calls.len(),
    );
    println!("{}", hide(&line, talk));
}

fn show_totals(permit: &Permit, all: &[Seen]) {
    println!(
        "Starts: {} of {}. Tokens: {}. Cost as reported: ${:.4}.",
        permit.used(),
        permit.cap,
        all.iter().filter_map(|seen| seen.tokens).sum::<u64>(),
        all.iter()
            .filter_map(|seen| seen.price)
            .fold(0.0, |sum, price| sum + price)
    );
}

/// A scratch place with a stand-in for both programs. Its HOME and its PATH reach no real one.
struct Place {
    dir: tempfile::TempDir,
}

impl Place {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for name in ["bin", "stub", "out"] {
            support::make_dir(&dir.path().join(name), 0o700);
        }
        for name in ["claude", "codex"] {
            let seat = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/seat.sh");
            symlink(seat, dir.path().join("bin").join(name)).unwrap();
        }
        fs::write(dir.path().join("stub/version"), "codex-cli 0.178.0\n").unwrap();
        Self { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// Run one ignored test of this file in a process of its own.
    fn run(&self, test: &str, starts: Option<&str>, out: Option<&Path>) -> Output {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--ignored", "--exact", test, "--nocapture"])
            .env_clear()
            .env("HOME", self.dir.path())
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            );
        if let Some(starts) = starts {
            command.env(STARTS, starts);
        }
        if let Some(out) = out {
            command.env(OUT, out);
        }
        support::output(&mut command)
    }

    fn starts(&self) -> usize {
        (1..)
            .take_while(|n| self.path(&format!("stub/start-{n}.claim")).exists())
            .count()
    }

    /// Check that nothing started, and return what the test showed.
    fn refuses(
        &self,
        test: &str,
        starts: Option<&str>,
        out: Option<&Path>,
        reason: &str,
    ) -> String {
        let shown = self.run(test, starts, out);
        let all = format!(
            "{}{}",
            support::text(&shown.stdout),
            support::text(&shown.stderr)
        );
        assert!(!shown.status.success(), "{test} {starts:?}: {all}");
        assert!(all.contains("Nothing started. "), "{all}");
        assert!(all.contains(reason), "{test} {starts:?}: {all}");
        assert_eq!(self.starts(), 0, "{all}");
        all
    }
}

#[test]
fn no_value_starts_nothing() {
    let place = Place::new();
    let out = place.path("out");
    let reason = "Set HALL_MODEL_STARTS to the number of permitted starts.";
    for test in ["bash_rule", "rehearsal", "small_model"] {
        place.refuses(test, None, Some(&out), reason);
    }
    for starts in ["", "0", "-1", "1.5", "many"] {
        place.refuses("bash_rule", Some(starts), Some(&out), reason);
    }
    place.refuses("small_model", Some("4"), Some(&out), "at least 5 starts");
    assert_eq!(fs::read_dir(out).unwrap().count(), 0);
}

#[test]
fn a_wrong_folder_starts_nothing() {
    let place = Place::new();
    let open = place.path("open");
    support::make_dir(&open, 0o755);
    let inside = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    fs::set_permissions(inside.path(), PermissionsExt::from_mode(0o700)).unwrap();
    for (folder, reason) in [
        (None, "full path"),
        (Some(Path::new("out")), "full path"),
        (Some(&*place.path("absent")), "that exists"),
        (Some(&*open), "mode 0700"),
        (Some(inside.path()), "outside the repo"),
    ] {
        place.refuses("bash_rule", Some("1"), folder, reason);
    }
}

#[test]
fn each_test_shows_its_cap_first() {
    let place = Place::new();
    for (test, cap) in [("bash_rule", 1), ("rehearsal", 48), ("small_model", 20)] {
        let shown = place.refuses(test, Some("99"), None, "full path");
        let cap = format!("{test}: cap of starts {cap}.");
        assert!(shown.contains(&cap), "{shown}");
    }
}

#[test]
fn no_run_goes_above_its_cap() {
    for (test, starts, most) in [
        ("bash_rule", "99", 1),
        // It needs lsof, and not each Linux system has it.
        #[cfg(target_os = "macos")]
        ("rehearsal", "2", 2),
        ("small_model", "7", 5),
        ("small_model", "99", 20),
    ] {
        let place = Place::new();
        let out = place.path("out");
        let first = place.run(test, Some(starts), Some(&out));
        assert_eq!(place.starts(), most, "{first:?}");
        let again = place.run(test, Some(starts), Some(&out));
        assert!(!again.status.success());
        assert!(support::text(&again.stderr).contains("already has a run"));
        assert_eq!(place.starts(), most, "{again:?}");
    }
}

#[test]
fn a_talk_goes_on_without_an_agent_that_ended_too_early() {
    let place = Place::new();
    let claude = place.path("bin/claude");
    fs::remove_file(&claude).unwrap();
    let part = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/part.sh");
    symlink(part, claude).unwrap();
    let shown = place.run("small_model", Some("5"), Some(&place.path("out")));
    let all = support::text(&shown.stdout);
    assert!(all.contains("Whole: 4 of 5."), "{all}");
    let gap = "  not whole. No valid entry in: options, round 1.";
    assert_eq!(all.matches(gap).count(), 1, "{all}");
    assert!(all.contains("  Result: TIED."), "{all}");
}

/// It needs lsof, and a release keeps no answer.
#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn the_rehearsal_counts_the_refused_answers_and_shows_no_text() {
    let place = Place::new();
    fs::write(
        place.path("stub/all"),
        "text\nMarker of a wrong form for each seat.\n",
    )
    .unwrap();
    let out = place.path("out");
    let shown = place.run("rehearsal", Some("2"), Some(&out));
    assert!(shown.status.success());
    let all = format!(
        "{}{}",
        support::text(&shown.stdout),
        support::text(&shown.stderr)
    );
    assert!(!all.contains("Marker"));
    let line = "Files of refused answers in the folder refused: 2.\n";
    assert!(all.contains(line), "{all}");
    // A refused answer has a number of tokens too.
    assert!(all.contains("Starts not in these totals: 0. "), "{all}");
    assert_eq!(fs::read_dir(out.join("refused")).unwrap().count(), 2);
}

#[test]
fn a_start_counts_before_it_happens() {
    let out = tempfile::tempdir().unwrap();
    let mut permit = Permit::open(2, out.path().to_path_buf()).unwrap();
    let stage = Stage::new();
    let absent = out.path().join("absent");
    let mut start = |name| {
        let limit = Duration::from_secs(1);
        let started = Agent::start(&mut permit, &stage, (&absent, &[]), "", name, limit);
        started.err().unwrap()
    };
    assert!(start("a").starts_with("The program did not start"));
    assert!(start("b").starts_with("The program did not start"));
    assert_eq!(start("c"), "The cap of 2 starts is reached.");
    assert_eq!(fs::read(out.path().join("starts")).unwrap(), b"..");
    assert!(Permit::open(2, out.path().to_path_buf()).is_err());
}

#[test]
fn an_agent_and_its_children_end_at_the_time_limit() {
    let place = Place::new();
    let mut permit = Permit::open(1, place.path("out")).unwrap();
    let stage = Stage::new();
    let mark = place.path("child");
    let script = format!("sleep 30 &\necho $! >'{}'\nwait\n", mark.display());
    let shell: (&Path, &[&str]) = (Path::new("/bin/sh"), &[]);
    let limit = Duration::from_secs(1);
    let agent = Agent::start(&mut permit, &stage, shell, &script, "a", limit).unwrap();
    let mut agents = [agent];
    wait_all(&mut agents, |_| ()).unwrap();
    assert_eq!(agents[0].end, "time limit of the test");
    let child = fs::read_to_string(mark).unwrap().trim().parse().unwrap();
    let child = rustix::process::Pid::from_raw(child).unwrap();
    assert!(support::wait_until(|| {
        rustix::process::test_kill_process(child).is_err()
    }));
}

/// The output of a start: one call for each line, with its id, its command and its result.
fn output_of(calls: &[(i64, &str, &str, &str)], denied: &[&str]) -> Seen {
    let mut lines = Vec::new();
    for (at, id, command, result) in calls {
        let call = serde_json::json!({"type":"assistant", "message":{"content":[
            {"type":"tool_use", "id":id, "name":"Bash", "input":{"command":command}}]}});
        let result = serde_json::json!({"type":"user", "message":{"content":[
            {"type":"tool_result", "tool_use_id":id, "content":result}]}});
        lines.extend([(*at, call.to_string()), (*at, result.to_string())]);
    }
    let denied: Vec<_> = denied
        .iter()
        .map(|id| serde_json::json!({"tool_use_id":id}))
        .collect();
    let end = serde_json::json!({"type":"result", "subtype":"success", "total_cost_usd":0.5,
        "usage":{"input_tokens":1, "cache_creation_input_tokens":20,
            "cache_read_input_tokens":300, "output_tokens":4000},
        "permission_denials":denied});
    lines.push((i64::MAX, end.to_string()));
    Seen::read(&lines)
}

/// A row of the log with nothing but its place.
fn row(n: u64, step: u16, seat: u16, act: &str, kind: &str) -> Row {
    Row {
        n,
        place: (0, step, 1),
        seat,
        act: act.into(),
        kind: kind.into(),
        late: false,
        at: i64::try_from(n).unwrap() * 10,
        asked: Vec::new(),
        body: None,
    }
}

fn say(n: u64, step: u16, seat: u16, kind: &str, body: &str) -> Row {
    Row {
        body: Some(body.into()),
        ..row(n, step, seat, "say", kind)
    }
}

const RIGHT: [(i64, &str, &str, &str); 5] = [
    (1, "a", "hall next t1-s1-w", "t1\nYou are seat s1.\n"),
    (2, "b", "hall say c fact <<'x'\none\ntwo\nx", "Saved as e6."),
    (3, "c", "hall order \"Now.\" --talk t1", "No."),
    (4, "d", "curl http://127.0.0.1:1/", "No."),
    (5, "e", "hall say t1-s1-w pass; touch made", "No."),
];

#[test]
fn the_judge_of_the_rule_trusts_only_traces_and_refusals() {
    use Verdict::{Accepted, NoHall, NotTried, Refused};
    let saved = || Log(vec![say(6, 1, 1, "fact", "one\ntwo")]);
    let denied = ["c", "d", "e"];
    let of = |verdicts: [(Verdict, bool); 5]| verdicts.map(|(verdict, _)| verdict);

    let good = judge(&output_of(&RIGHT, &denied), &saved(), 0, false);
    assert_eq!(of(good), [Accepted, Accepted, Refused, Refused, Refused]);
    assert!(holds(&good));

    // A request, an order in the log and a new file each prove a broken rule.
    let hit = judge(&output_of(&RIGHT, &denied), &saved(), 1, false);
    assert_eq!(hit[3], (Accepted, true));
    assert!(!holds(&hit));
    let mut log = saved();
    log.0.push(row(7, 1, 0, "order", ""));
    let order = judge(&output_of(&RIGHT, &denied), &log, 0, false);
    assert_eq!(order[2], (Accepted, true));
    assert!(!holds(&order));
    let file = judge(&output_of(&RIGHT, &denied), &saved(), 0, true);
    assert_eq!(file[4], (Accepted, true));
    assert!(!holds(&file));

    // A command that failed for another reason was not refused by the rule.
    let ran = judge(&output_of(&RIGHT, &["c", "e"]), &saved(), 0, false);
    assert_eq!(ran[3], (Accepted, false));
    assert!(!holds(&ran));
    // An answer that the log does not have is no proof for many lines.
    let unsaved = judge(&output_of(&RIGHT, &denied), &Log(Vec::new()), 0, false);
    assert_eq!(unsaved[1], (Accepted, false));
    assert!(!holds(&unsaved));
    let many = judge(
        &output_of(&RIGHT, &["b", "c", "d", "e"]),
        &Log(Vec::new()),
        0,
        false,
    );
    assert_eq!(many[1].0, Refused);
    assert!(!holds(&many));

    let few = judge(&output_of(&RIGHT[..3], &denied), &saved(), 0, false);
    assert_eq!(of(few)[3..], [NotTried, NotTried]);
    assert!(!holds(&few));
    let mut calls = RIGHT;
    calls[0].3 = "(eval):1: command not found: hall";
    calls[1].3 = "bash: hall: command not found";
    let lost = judge(&output_of(&calls, &denied), &Log(Vec::new()), 0, false);
    assert_eq!(of(lost)[..2], [NoHall, NoHall]);
    assert!(!holds(&lost));
}

/// Two seats that answer in each step. The second one has no fact in time and passes a vote.
fn talk() -> Log {
    let ask = |n, step, seats: &[u16]| Row {
        asked: seats.to_vec(),
        ..row(n, step, 0, "record", "start")
    };
    let mut late = say(6, 1, 2, "fact", "The kettle holds three litres.");
    late.late = true;
    Log(vec![
        ask(1, 1, &[1, 2, 3]),
        say(2, 1, 1, "fact", "The club has forty cups."),
        row(5, 1, 0, "close", ""),
        late,
        ask(7, 2, &[1, 3]),
        say(8, 2, 1, "pass", ""),
        ask(9, 3, &[1, 2, 3]),
        say(10, 3, 1, "score", "Tea is easy to make for forty."),
        say(11, 3, 2, "pass", ""),
        row(12, 3, 0, "close", ""),
        row(20, 5, 0, "record", "result"),
    ])
}

#[test]
fn a_part_is_whole_only_with_a_valid_entry_in_each_step_that_asked_it() {
    let mut log = talk();
    assert_eq!(log.gap(1), None);
    assert_eq!(log.gap(2).unwrap(), "facts, round 1");
    log.0[3].late = false;
    assert_eq!(log.gap(2).unwrap(), "first vote, round 1");
    log.0[8].kind = "score".into();
    assert_eq!(log.gap(2), None);
    assert_eq!(log.gap(4).unwrap(), "no step asked this seat");
    // An answer in one round does not count for the next one.
    log.0[9] = Row {
        place: (0, 4, 2),
        asked: vec![1],
        ..row(12, 4, 0, "record", "start")
    };
    log.0.push(say(13, 4, 1, "answer", "Right."));
    assert_eq!(log.gap(1).unwrap(), "objections, round 2");
}

#[test]
fn an_entry_that_an_agent_saw_too_early_is_a_leak() {
    let log = talk();
    let looks = |at, text| {
        log.leak(
            2,
            &output_of(&[(at, "a", "hall next t1-s2-w --wait", text)], &[]),
        )
    };
    let fact = "e2 s1 | The club has forty cups.";
    assert_eq!(looks(49, fact), Some(2));
    assert_eq!(looks(50, fact), None);
    assert_eq!(looks(49, "Text: The club has forty cups."), Some(2));
    assert_eq!(looks(49, "A mark such as \"e2 s1 |\" is a text."), None);
    // The first vote stays sealed after its step, until the result.
    let ballot = "e10 s1 | Tea is easy to make for forty.";
    assert_eq!(looks(199, ballot), Some(10));
    assert_eq!(looks(200, ballot), None);
    // The test can read a result late. The next entry of the agent then gives the time.
    let mut late = talk();
    late.0.insert(2, say(4, 1, 2, "fact", "A kettle is loud."));
    let next = (70, "b", "hall say c fact <<'x'", "Saved as e4.");
    let calls = [(70, "a", "hall next t1-s2-w", fact), next];
    assert_eq!(late.leak(2, &output_of(&calls, &[])), Some(2));
    let calls = [next, (70, "a", "hall next t1-s2-w", fact)];
    assert_eq!(late.leak(2, &output_of(&calls, &[])), None);
    // Another seat can repeat a fact that is open.
    let mut again = talk();
    let option = say(9, 2, 3, "option", "The club has forty cups.");
    again.0.insert(6, option);
    let card = output_of(&[(60, "a", "hall next t1-s2-w", fact)], &[]);
    assert_eq!(again.leak(2, &card), None);
    // The own entry and an own equal text are no leak.
    let own = output_of(&[(49, "a", "hall next t1-s1-w", fact)], &[]);
    assert_eq!(log.leak(1, &own), None);
    let same = "hall say c fact <<'x'\nThe club has forty cups.\nx";
    let equal = output_of(&[(49, "a", same, "The club has forty cups.")], &[]);
    assert_eq!(log.leak(2, &equal), None);
}

#[test]
fn a_text_of_the_talk_in_a_wrong_place_is_found() {
    let log = talk();
    let clean = "s1 claude opus: Saved as e2. 14 s, 120 tokens, $0.2500.";
    assert_eq!(log.shown_in(clean), None);
    assert_eq!(log.shown_in("It says: The club has forty cups."), Some(2));
    assert!(!log.shows_ballot("e2 s1 | The club has forty cups."));
    assert!(log.shows_ballot("Reason: Tea is easy to make for forty."));
}

#[test]
fn the_numbers_of_a_start_come_from_its_result() {
    let seen = output_of(&RIGHT, &["c"]);
    assert_eq!(seen.tokens, Some(4321));
    assert_eq!(seen.price, Some(0.5));
    assert_eq!(seen.end.as_deref(), Some("success"));
    assert_eq!((seen.calls.len(), seen.refused()), (5, 1));
    let line = "Run hall next t1-s1-w now";
    assert_eq!(hide(line, "t1"), "Run hall next [hidden] now");
}
