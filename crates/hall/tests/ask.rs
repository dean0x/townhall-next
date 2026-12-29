//! Ask from a terminal, with invented questions and local stand-ins.

#[path = "support/ask.rs"]
mod ask;
mod support;

use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt;
#[cfg(debug_assertions)]
use std::os::unix::net::UnixDatagram;
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use serde_json::Value;
#[cfg(debug_assertions)]
use support::Process;
use support::{Capture, Home, text};

fn output(cmd: &mut Command) -> Output {
    Capture::start(cmd, Stdio::piped()).wait()
}

const QUESTION: &str = "Which shelf can hold the meter?";

fn terminal(home: &Home, args: &[&str]) -> (i32, String) {
    ran(&mut ask::terminal(home, args))
}

fn ran(cmd: &mut Command) -> (i32, String) {
    let out = output(cmd);
    (
        out.status
            .code()
            .unwrap_or_else(|| panic!("The terminal ended with a signal.")),
        text(&out.stdout).replace('\r', ""),
    )
}

fn json(home: &Home, args: &[&str]) -> Value {
    let (exit, shown) = terminal(home, args);
    let reply: Value = serde_json::from_str(&shown).unwrap_or_else(|_| panic!("{shown}"));
    assert_eq!(reply["exit"], exit, "{shown}");
    reply
}

fn starts(home: &Home) -> usize {
    fs::read_dir(home.dir().join("stub"))
        .unwrap_or_else(|error| panic!("{error}"))
        .flatten()
        .filter(|e| e.path().is_dir())
        .count()
}

fn talk_count(home: &Home) -> i64 {
    let db = rusqlite::Connection::open(home.path.join("hall.db"))
        .unwrap_or_else(|error| panic!("{error}"));
    db.query_row("SELECT count(*) FROM talk", [], |row| row.get(0))
        .unwrap_or_else(|error| panic!("{error}"))
}

#[test]
fn a_question_opens_one_talk_with_five_default_agents() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let reply = json(&home, &["ask", QUESTION, "--json"]);
    assert_eq!(reply["exit"], 0, "{reply}");
    let data = &reply["data"];
    assert_eq!(data["models"][0]["model"], "default");
    assert_eq!(data["models"][0]["program"], "claude");
    assert_eq!(talk_count(&home), 1);
    let id = data["talk"].as_str().unwrap();
    assert!(home.run(&["result", id]).status.success());
    let db = rusqlite::Connection::open(home.path.join("hall.db")).unwrap();
    let bytes: Vec<u8> = db
        .query_row("SELECT bytes FROM format", [], |row| row.get(0))
        .unwrap();
    let format = hall_core::format::Format::parse(std::str::from_utf8(&bytes).unwrap()).unwrap();
    assert_eq!(format.name(), "decision");
    let first_answers: i64 = db
        .query_row(
            "SELECT COUNT(DISTINCT seat) FROM entry WHERE step = 1 AND act = 'say'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(first_answers, 5);
    assert!(starts(&home) >= 5);
    assert!(!reply.to_string().contains("-lead-"));
    assert!(!reply.to_string().contains("hall join"));
    let file = fs::read_dir(home.dir().join("stub"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(
        fs::read_to_string(file.join("args"))
            .unwrap()
            .starts_with("claude\n")
    );
}

fn open_for_ruling(home: &Home, question: &str) -> String {
    let open = json(
        home,
        &[
            "open", "decision", question, "--seats", "5", "--ruling", "--json",
        ],
    );
    assert_eq!(open["exit"], 0, "{open}");
    open["data"]["talk"]
        .as_str()
        .unwrap_or_else(|| panic!("No open talk: {open}"))
        .to_owned()
}

#[test]
fn a_question_that_waits_for_a_ruling_names_the_next_command() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let id = open_for_ruling(&home, QUESTION);
    fs::write(home.dir().join("stub/draw"), "").unwrap();
    let (exit, shown) = terminal(&home, &["run", &id, "--claude", "default=5"]);
    assert_eq!(exit, 0, "{shown}");
    let before = starts(&home);
    assert!(before > 0);
    let (exit, result) = terminal(&home, &["result", &id]);
    assert_eq!(exit, 0, "{result}");
    let decision = result.lines().last().unwrap();
    assert!(
        decision.starts_with(&format!("You decide. Run hall rule {id}-o")),
        "{result}"
    );
    assert!(decision.contains(" LETTER."), "{result}");

    let (exit, shown) = terminal(&home, &["ask", QUESTION, "--format", "review"]);
    assert_eq!(exit, 2, "{shown}");
    assert_eq!(
        shown,
        format!(
            "Checking claude.\nThis question is open already. The agents are done, and it waits for your decision. Nothing started.\nTo decide, run: hall result {id}. Its last lines name the command for your decision.\n"
        )
    );
    let (exit, shown) = terminal(&home, &["ask", QUESTION, "--details"]);
    assert_eq!(exit, 2, "{shown}");
    assert_eq!(
        shown,
        format!(
            "Checking claude.\nThis question is open as {id}. It waits for a ruling. No agent started. Run hall result {id}.\n"
        )
    );
    assert_eq!(starts(&home), before);
    assert_eq!(talk_count(&home), 1);
}

/// The same terminal, with the mark of an agent session.
fn agent(home: &Home, args: &[&str]) -> (i32, String) {
    ran(ask::terminal(home, args).env("AI_AGENT", ""))
}

const FIVE: [&str; 2] = ["--claude", "default=5"];

#[test]
fn an_agent_with_no_program_flag_starts_nothing_and_reads_the_command() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    for (flags, cap) in [
        (&[][..], 60),
        (&["--no-codex"][..], 60),
        (&["--lead", "t2222-lead-abcdefgh"][..], 60),
        (&["--starts", "40", "--details"][..], 40),
    ] {
        let mut args = vec!["ask", QUESTION];
        args.extend(flags);
        let (exit, shown) = agent(&home, &args);
        assert_eq!(exit, 2, "{shown}");
        assert_eq!(
            shown,
            format!(
                "The hall sees no person at a terminal, so name the agents: add --claude default=5.\n\
5 agents make about 30 starts, at most {cap}, on the account of the user. No talk opened.\n"
            )
        );
    }
    assert!(!home.path.exists());
    assert_eq!(starts(&home), 0);
    assert!(calls(&home).is_empty());
}

#[test]
fn the_refusal_counts_the_starts_as_the_talk_of_these_inputs_does() {
    // So many options leave fewer agents to ask for more of them.
    let many: Vec<String> = (1..=10)
        .flat_map(|n| ["--option".into(), format!("Shelf {n} in the hall.")])
        .collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    for inputs in [&["--format", "review"][..], &many[..]] {
        let home = Home::new();
        ask::stand_ins(&home);
        let _server = home.stop_on_drop();
        let mut args = vec!["ask", QUESTION];
        args.extend(inputs);
        let (exit, refusal) = agent(&home, &args);
        assert_eq!(exit, 2, "{refusal}");
        args.extend(FIVE);
        args.extend(["--starts", "1"]);
        let (exit, shown) = agent(&home, &args);
        assert_eq!(exit, 1, "{shown}");
        let about = shown
            .split_once("About ")
            .and_then(|(_, rest)| rest.split_once(" starts"))
            .unwrap_or_else(|| panic!("{shown}"))
            .0;
        assert!(
            refusal.contains(&format!(
                "\n5 agents make about {about} starts, at most 60,"
            )),
            "{about} {refusal}"
        );
    }
}

/// The word of the line that only the open of an agent shows.
fn lead_word(shown: &str) -> String {
    shown
        .lines()
        .find_map(|line| {
            line.strip_prefix("Lead word: ")?
                .strip_suffix(". To go on later, add --lead and this word to the same command.")
        })
        .unwrap_or_else(|| panic!("{shown}"))
        .to_owned()
}

/// Open a talk as an agent, and stop its runner at the first start.
fn agent_talk(home: &Home) -> (String, String) {
    let (exit, shown) = agent(home, &["ask", QUESTION, FIVE[0], FIVE[1], "--starts", "1"]);
    assert_eq!(exit, 1, "{shown}");
    let word = lead_word(&shown);
    let (talk, secret) = word
        .split_once("-lead-")
        .unwrap_or_else(|| panic!("{word}"));
    assert_eq!(secret.len(), 8);
    assert!(
        shown.starts_with(&format!(
            "Checking claude.\n\
Lead word: {word}. To go on later, add --lead and this word to the same command.\n\
Talk {talk}, decision: the agents choose one option. For other formats, run hall format.\n\
5 agents (claude default). About 30 starts, at most 1. Ctrl-C stops them.\n"
        )),
        "{shown}"
    );
    assert_eq!(shown.matches(&word).count(), 1, "{shown}");
    (talk.to_owned(), word)
}

fn needs_word(talk: &str) -> String {
    format!(
        "This question is open as {talk}. Give --lead, or type the command in your own terminal."
    )
}

#[test]
fn an_agent_goes_on_only_with_the_word_and_a_terminal_shows_none() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let (talk, word) = agent_talk(&home);
    let again = ["ask", QUESTION, FIVE[0], FIVE[1]];
    let (exit, shown) = agent(&home, &again);
    assert_eq!(exit, 5, "{shown}");
    assert_eq!(shown, format!("Checking claude.\n{}\n", needs_word(&talk)));
    // The process ended. The word alone starts it again.
    assert_eq!(terminal(&home, &["serve", "--stop"]).0, 0);
    assert_eq!(starts(&home), 1);
    let (exit, shown) = terminal(&home, &["ask", QUESTION, "--lead", &word]);
    assert_eq!(exit, 2, "{shown}");
    assert_eq!(shown, "Use a terminal and leave out --lead.\n");
    assert_eq!(starts(&home), 1);
    let (exit, shown) = agent(&home, &["ask", QUESTION, FIVE[0], FIVE[1], "--lead", &word]);
    assert_eq!(exit, 0, "{shown}");
    assert!(
        shown.starts_with(&format!(
            "Checking claude.\n\
This question is open as {talk} (decision, 5 seats). The hall goes on with it.\n\
5 agents (claude default). At most 60 starts, 1 used. Ctrl-C stops them.\n"
        )),
        "{shown}"
    );
    assert!(shown.contains(&format!("hall result {talk}")), "{shown}");
    assert!(!shown.contains("-lead-"), "{shown}");
    assert!(starts(&home) > 5);
    assert_eq!(talk_count(&home), 1);
}

#[test]
fn a_word_that_does_not_fit_starts_and_opens_nothing() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let (talk, word) = agent_talk(&home);
    let invalid =
        "Invalid seat or lead word. Check the word and run the same command again.".to_owned();
    let other_question =
        format!("The lead word is for {talk}, and its question is another one. No agent started.");
    let mismatch = |difference: &str| {
        format!(
            "This question is open as {talk} (decision, 5 seats). {difference}\n\
No agent started. Use the same format, seats and options as before."
        )
    };
    let wrong = format!("{talk}-lead-22222222");
    assert_ne!(wrong, word);
    let none = "t2222-lead-abcdefgh";
    assert!(!word.starts_with("t2222-"));
    let seat = format!("{talk}-s1-abcdefgh");
    let changed = "Which shelf can hold the clock?";
    let refused = |question: &str, flags: &[&str], word: &str, exit: i32, text: &str| {
        let mut args = vec!["ask", question, "--lead", word];
        args.extend(flags);
        if !flags.contains(&"--claude") {
            args.extend(FIVE);
        }
        let before = (talk_count(&home), starts(&home));
        let (got, shown) = agent(&home, &args);
        assert_eq!(got, exit, "{flags:?} {shown}");
        assert_eq!(shown, format!("Checking claude.\n{text}\n"), "{flags:?}");
        assert_eq!((talk_count(&home), starts(&home)), before, "{flags:?}");
    };
    refused(QUESTION, &[], &wrong, 2, &invalid);
    refused(QUESTION, &[], none, 2, &invalid);
    refused(QUESTION, &[], "not-a-word", 2, &invalid);
    refused(QUESTION, &[], &seat, 2, &invalid);
    refused(changed, &[], &word, 2, &other_question);
    refused(
        QUESTION,
        &["--format", "review"],
        &word,
        2,
        &mismatch("Your command asks for review, 5 seats."),
    );
    refused(
        QUESTION,
        &["--claude", "default=3"],
        &word,
        2,
        &mismatch("Your command asks for decision, 3 seats."),
    );
    refused(
        QUESTION,
        &["--option", "A shelf at the door."],
        &word,
        2,
        &mismatch("Your command has other options."),
    );
    let (exit, shown) = agent(&home, &["ask", QUESTION, FIVE[0], FIVE[1], "--lead", &word]);
    assert_eq!(exit, 0, "{shown}");
    let ended = format!("{talk} ended. Run hall result {talk}. For a new talk, leave out --lead.");
    refused(QUESTION, &[], &word, 3, &ended);
    refused(changed, &[], &word, 3, &ended);
}

#[test]
fn an_agent_reads_no_word_of_the_talk_of_a_terminal() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let first = json(&home, &["ask", QUESTION, "--starts", "1", "--json"]);
    let talk = first["data"]["talk"].as_str().unwrap();
    let text = needs_word(talk);
    for flags in [
        &FIVE[..],
        &["--codex", "default=5"][..],
        &["--claude", "default=3", "--format", "review"][..],
    ] {
        let mut args = vec!["ask", QUESTION];
        args.extend(flags);
        let (exit, shown) = agent(&home, &args);
        assert_eq!(exit, 5, "{shown}");
        assert!(shown.ends_with(&format!("\n{text}\n")), "{shown}");
        assert!(!shown.contains("-lead-"), "{shown}");
        args.push("--json");
        let (exit, shown) = agent(&home, &args);
        assert_eq!(exit, 5, "{shown}");
        assert!(shown.contains(&text), "{shown}");
        assert!(!shown.contains("lead-"), "{shown}");
        assert!(!shown.contains("\"lead\""), "{shown}");
    }
    assert_eq!(starts(&home), 1);
    assert_eq!(talk_count(&home), 1);
}

/// Run this command against a process that holds at one stage of its first save.
#[cfg(debug_assertions)]
fn held(home: &Home, mut cmd: Command, stage: &str, at_stage: impl FnOnce()) -> (i32, String) {
    let path = home.dir().join("events");
    let events = UnixDatagram::bind(&path).unwrap_or_else(|error| panic!("{error}"));
    events
        .set_read_timeout(Some(Duration::from_secs(8)))
        .unwrap_or_else(|error| panic!("{error}"));
    let _process = Process(
        home.command(&["serve", "--detached"])
            .env("HALL_TEST_EVENTS", &path)
            .env("HALL_TEST_HOLD", stage)
            .stdin(Stdio::null())
            .spawn()
            .unwrap_or_else(|error| panic!("{error}")),
    );
    assert!(home.wait_for_answer());
    let run = Capture::start(&mut cmd, Stdio::piped());
    let mut bytes = [0; 64];
    let writer = (0..50).find_map(|_| {
        let (n, from) = events
            .recv_from(&mut bytes)
            .unwrap_or_else(|error| panic!("{error}"));
        let path = from.as_pathname().map(std::path::Path::to_path_buf);
        path.filter(|_| &bytes[..n] == stage.as_bytes())
    });
    let writer = writer.unwrap_or_else(|| panic!("The process did not hold at {stage}."));
    at_stage();
    events
        .send_to(b"c", writer)
        .unwrap_or_else(|error| panic!("{error}"));
    let out = run.wait();
    // The next command starts a process with no hold.
    assert_eq!(terminal(home, &["serve", "--stop"]).0, 0);
    (
        out.status.code().unwrap_or(-1),
        text(&out.stdout).replace('\r', ""),
    )
}

/// The command is gone before the answer comes.
#[cfg(debug_assertions)]
fn lose_answer(home: &Home) {
    let pid =
        fs::read_to_string(home.dir().join("ask.pid")).unwrap_or_else(|error| panic!("{error}"));
    let pid = pid
        .trim()
        .parse()
        .ok()
        .and_then(Pid::from_raw)
        .unwrap_or_else(|| panic!("No process id: {pid}"));
    kill_process(pid, Signal::KILL).unwrap_or_else(|error| panic!("{error}"));
}

/// A folder in the place of the words file, so the process can not save the file.
#[cfg(debug_assertions)]
fn block_words(home: &Home) {
    let db = rusqlite::Connection::open(home.path.join("hall.db"))
        .unwrap_or_else(|error| panic!("{error}"));
    let talk: String = db
        .query_row("SELECT id FROM talk", [], |row| row.get(0))
        .unwrap_or_else(|error| panic!("{error}"));
    fs::create_dir(home.path.join(format!("{talk}.words")))
        .unwrap_or_else(|error| panic!("{error}"));
}

#[cfg(debug_assertions)]
const NOT_SAVED: &str = "The question was saved, but the hall could not save its words. Run the same hall ask command again";

#[cfg(debug_assertions)]
#[test]
fn a_replay_gives_an_agent_no_word() {
    for (opener, lost) in [("terminal", true), ("terminal", false), ("agent", true)] {
        let home = Home::new();
        ask::stand_ins(&home);
        let _server = home.stop_on_drop();
        let args = ["ask", QUESTION, FIVE[0], FIVE[1]];
        let mut first = ask::terminal(&home, &args);
        if opener == "agent" {
            first.env("AI_AGENT", "");
        }
        if lost {
            let (exit, shown) = held(&home, first, "before_answer", || lose_answer(&home));
            assert_ne!(exit, 0, "{shown}");
        } else {
            let (exit, shown) = held(&home, first, "after_commit", || block_words(&home));
            assert_eq!(exit, 5, "{shown}");
            assert!(shown.ends_with(&format!("\n{NOT_SAVED}.\n")), "{shown}");
        }
        assert_eq!(talk_count(&home), 1, "{opener} {lost}");
        let (exit, shown) = agent(&home, &args);
        assert_eq!(exit, 5, "{opener} {lost} {shown}");
        assert!(
            shown.starts_with("Checking claude.\nThis question is open as t"),
            "{shown}"
        );
        assert!(
            shown.ends_with(". Give --lead, or type the command in your own terminal.\n"),
            "{shown}"
        );
        assert!(!shown.contains("-lead-"), "{shown}");
        assert_eq!(starts(&home), 0);
        assert_eq!(talk_count(&home), 1);
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_repeat_of_a_lost_ask_whose_talk_ended_names_its_result_and_then_opens_a_new_one() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let args = ["ask", QUESTION, "--starts", "1"];
    let (exit, shown) = held(&home, ask::terminal(&home, &args), "before_answer", || {
        lose_answer(&home)
    });
    assert_ne!(exit, 0, "{shown}");
    let db = rusqlite::Connection::open(home.path.join("hall.db")).unwrap();
    let talk: String = db
        .query_row("SELECT id FROM talk", [], |row| row.get(0))
        .unwrap();
    drop(db);
    assert_eq!(terminal(&home, &["stop", &talk]).0, 0);
    let (exit, shown) = terminal(&home, &args);
    assert_eq!(exit, 3, "{shown}");
    assert_eq!(
        shown,
        format!(
            "Checking claude.\n{talk} ended. Run hall result {talk}. For a new talk, run the same command again.\n"
        )
    );
    assert_eq!((talk_count(&home), starts(&home)), (1, 0));
    let (exit, shown) = terminal(&home, &args);
    assert_eq!(exit, 1, "{shown}");
    assert_eq!((talk_count(&home), starts(&home)), (2, 1));
}

#[cfg(debug_assertions)]
#[test]
fn an_agent_that_opened_a_talk_reads_its_word_also_if_the_words_file_failed() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let mut first = ask::terminal(&home, &["ask", QUESTION, FIVE[0], FIVE[1], "--json"]);
    first.env("AI_AGENT", "");
    let (exit, shown) = held(&home, first, "after_commit", || block_words(&home));
    assert_eq!(exit, 5, "{shown}");
    let reply: Value = serde_json::from_str(&shown).unwrap_or_else(|_| panic!("{shown}"));
    assert_eq!(
        reply["text"],
        format!("{NOT_SAVED} with --lead and the lead word.")
    );
    let word = reply["data"]["lead"]
        .as_str()
        .unwrap_or_else(|| panic!("{shown}"));
    assert!(word.contains("-lead-"), "{shown}");
    assert_eq!(starts(&home), 0);
}

#[test]
fn a_repeat_goes_on_when_the_options_have_another_order() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let first = json(
        &home,
        &[
            "ask",
            QUESTION,
            "--option",
            "On the wall.",
            "--option",
            "On the floor.",
            "--starts",
            "6",
            "--json",
        ],
    );
    assert_eq!(first["exit"], 1, "{first}");
    assert_eq!(first["data"]["starts"], 6);
    let again = json(
        &home,
        &[
            "ask",
            "Which shelf can hold the meter",
            "--option",
            "on the floor",
            "--option",
            "on the wall",
            "--starts",
            "7",
            "--json",
        ],
    );
    assert_eq!(again["exit"], 1, "{again}");
    assert_eq!(again["data"]["starts"], 7);
    assert_eq!(again["data"]["talk"], first["data"]["talk"]);
    assert_eq!(talk_count(&home), 1);
    assert_eq!(starts(&home), 7);
}

#[test]
fn different_inputs_get_a_repair_without_private_text() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let first = json(
        &home,
        &[
            "ask",
            QUESTION,
            "--option",
            "A shelf at the door.",
            "--starts",
            "1",
            "--json",
        ],
    );
    let id = first["data"]["talk"].as_str().unwrap();
    for (flags, reason) in [
        (["--format", "review"], "another format"),
        (["--claude", "default=3"], "another number of agents"),
        (["--option", "A shelf in the hall."], "other options"),
    ] {
        let (exit, shown) = terminal(&home, &["ask", QUESTION, flags[0], flags[1]]);
        assert_eq!(exit, 2, "{shown}");
        assert!(
            shown.contains(&format!("with {reason}. Nothing started.")),
            "{shown}"
        );
        assert!(
            shown.contains("hall ask \"the same question\" --format decision --claude default=5")
        );
        assert!(shown.contains("Add the same --option texts as before."));
        assert!(shown.contains(&format!("hall stop {id}.")));
        assert!(!shown.contains(QUESTION));
        assert!(!shown.contains("A shelf"));
    }
    let log = json(&home, &["ask", QUESTION, "--json"]);
    assert_eq!(log["exit"], 2);
    assert!(
        log["text"]
            .as_str()
            .unwrap()
            .contains("Your command has other options.")
    );
    assert_eq!(starts(&home), 1);
    assert_eq!(talk_count(&home), 1);
    assert_eq!(terminal(&home, &["stop", id]).0, 0);
    let new = json(&home, &["ask", QUESTION, "--starts", "1", "--json"]);
    assert_ne!(new["data"]["talk"], id);
    assert_eq!(talk_count(&home), 2);
}

#[test]
fn wrong_inputs_open_nothing() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    for flags in [
        ["--format", "not-a-format"],
        ["--claude", "default=2"],
        ["--claude", "-not-a-model=5"],
        ["--dir", "not-a-folder"],
    ] {
        let (exit, shown) = terminal(&home, &["ask", QUESTION, flags[0], flags[1]]);
        assert_eq!(exit, 2, "{shown}");
        assert!(!shown.contains(QUESTION));
        assert!(!shown.contains(flags[1]));
        assert!(!shown.contains("--seats"));
    }
    assert_eq!(talk_count(&home), 0);
    assert_eq!(starts(&home), 0);
}

#[test]
fn a_dash_keeps_the_question_out_of_program_arguments() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let input = home.dir().join("question");
    fs::write(&input, format!("{QUESTION}\n")).unwrap();
    let out = output(
        ask::terminal(&home, &["ask", "-", "--starts", "1", "--json"])
            .env("HALL_TEST_INPUT", input),
    );
    let shown = text(&out.stdout).replace('\r', "");
    let data: Value = serde_json::from_str(&shown).unwrap_or_else(|_| panic!("{shown}"));
    assert_eq!(data["data"]["starts"], 1, "{shown}");
    let starts = fs::read_dir(home.dir().join("stub")).unwrap();
    for start in starts {
        let dir = start.unwrap().path();
        assert!(
            !fs::read_to_string(dir.join("args"))
                .unwrap()
                .contains(QUESTION)
        );
    }
    let db = rusqlite::Connection::open(home.path.join("hall.db")).unwrap();
    let stored: String = db
        .query_row("SELECT text FROM body WHERE n = 1", [], |row| row.get(0))
        .unwrap();
    assert_eq!(stored, QUESTION);
}

#[cfg(debug_assertions)]
#[test]
fn the_cap_counts_starts_across_two_asks() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    fs::write(home.dir().join("stub/fail"), "").unwrap();
    let args = ["ask", QUESTION, "--starts", "16", "--json"];
    let first = json(&home, &args);
    assert_eq!(first["exit"], 1, "{first}");
    assert_eq!(first["data"]["starts"], 15);
    assert_eq!(starts(&home), 15);
    let second = json(&home, &args);
    assert_eq!(second["exit"], 1, "{second}");
    assert_eq!(second["data"]["talk"], first["data"]["talk"]);
    assert_eq!(second["data"]["cap"], 16);
    assert_eq!(starts(&home), 16);
    assert!(
        second["text"]
            .as_str()
            .unwrap()
            .contains("cap of starts (16)")
    );
}

#[test]
fn a_process_that_starts_after_a_lost_greeting_is_not_a_child_of_ask() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let old = listen(&home);
    let run = Capture::start(
        &mut ask::terminal(&home, &["ask", QUESTION, "--json"]),
        Stdio::piped(),
    );
    let connection = accept_within(&old);
    drop(old);
    fs::remove_file(home.path.join("hall.sock")).unwrap();
    drop(connection);
    assert!(home.wait_for_answer());
    let starter = fs::read_to_string(home.dir().join("ask.pid")).unwrap();
    let starter = Pid::from_raw(starter.trim().parse().unwrap()).unwrap();
    let server = home.server_pid().unwrap();
    let parent = support::output(Command::new("/bin/ps").args([
        "-o",
        "ppid=",
        "-p",
        &server.as_raw_nonzero().to_string(),
    ]));
    assert!(parent.status.success());
    let parent: i32 = text(&parent.stdout).trim().parse().unwrap();
    assert_ne!(parent, starter.as_raw_nonzero().get());
    assert!(rustix::process::test_kill_process(starter).is_ok());
    assert_eq!(run.wait().status.code(), Some(0));
    assert!(home.run(&["verify"]).status.success());
    assert_eq!(talk_count(&home), 1);
}

#[test]
fn a_process_without_saved_inputs_starts_nothing() {
    use serde_json::json;
    use support::large_why::Peer;

    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let listener = listen(&home);
    let run = Capture::start(
        &mut ask::terminal(&home, &["ask", QUESTION, "--json"]),
        Stdio::piped(),
    );
    let mut open = accept(&listener, "open");
    open.send(json!({"exit":0,"text":"Unprinted receipt text.","data":{"talk":"t1234","words_saved":true}}));
    let mut run_data = accept(&listener, "run");
    run_data.send(json!({"exit":0,"text":"Unprinted run text.","data":{"seats":5,"width":5}}));
    let out = run.wait();
    assert_eq!(out.status.code(), Some(5));
    let shown = text(&out.stdout);
    assert!(shown.contains("No agent started. Run hall watch."));
    assert!(!shown.contains("Unprinted"));
    assert_eq!(starts(&home), 0);

    fn accept(listener: &std::os::unix::net::UnixListener, op: &str) -> Peer {
        use std::io::BufReader;
        use std::time::Duration;
        let stream = accept_within(listener);
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let mut peer = Peer(BufReader::new(stream));
        peer.send(json!({"protocol":support::PROTOCOL,"version":"0.4.0"}));
        assert_eq!(peer.receive()["protocol"], support::PROTOCOL);
        assert_eq!(peer.receive()["call"]["op"], op);
        peer
    }
}

fn listen(home: &Home) -> std::os::unix::net::UnixListener {
    use std::os::unix::net::UnixListener;

    support::make_dir(&home.path, 0o700);
    let listener =
        UnixListener::bind(home.path.join("hall.sock")).unwrap_or_else(|error| panic!("{error}"));
    listener
        .set_nonblocking(true)
        .unwrap_or_else(|error| panic!("{error}"));
    listener
}

fn accept_within(listener: &std::os::unix::net::UnixListener) -> std::os::unix::net::UnixStream {
    let mut socket = None;
    assert!(support::wait_within(Duration::from_secs(4), || {
        socket = listener.accept().ok();
        socket.is_some()
    }));
    socket
        .unwrap_or_else(|| panic!("The hall did not connect."))
        .0
}

#[test]
fn ask_finishes_the_votes_and_leaves_the_decision_to_the_person() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let id = open_for_ruling(&home, QUESTION);
    let (exit, shown) = terminal(&home, &["ask", QUESTION]);
    assert_eq!(exit, 0, "{shown}");
    assert!(shown.starts_with("Checking claude.\n5 Claude agents go on with this question. They started 0 times on your Claude plan, at most 60. Ctrl-C stops them.\n"), "{shown}");
    assert!(
        shown.contains(&format!("\nThe agents are done, and the question waits for your decision.\nTo decide, run: hall result {id}. Its last lines name the command for your decision.\nThe agents started ")),
        "{shown}"
    );
    assert!(
        shown
            .lines()
            .last()
            .unwrap()
            .starts_with("The agents started "),
        "{shown}"
    );
    assert_eq!(talk_count(&home), 1);
}

#[test]
fn the_first_use_of_a_person_shows_the_whole_screen() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let (exit, shown) = terminal(&home, &["ask", QUESTION]);
    assert_eq!(exit, 0, "{shown}");
    let first = "Checking claude.\n\
5 Claude agents answer this together. They start about 30 times on your Claude plan, at most 60. Ctrl-C stops them.\n\
They see only your question. Add --dir . to let them read this folder.\n\
The agents collect facts.\n\
5 of 5 answered. The agents collect options.\n\
5 of 5 answered. The agents give the first vote.\n\
5 of 5 answered. The agents discuss objections, round 1 of 2.\n\
5 of 5 answered. The agents discuss objections, round 2 of 2.\n\
1 of 1 answered. The agents give the last vote.\n\n";
    assert!(shown.starts_with(first), "{shown}");
    assert!(shown.contains("\nAnswer:\n> "), "{shown}");
    assert!(shown.contains("\nDetails: hall result "), "{shown}");
    assert!(shown.ends_with("The agents started 26 times, at most 60. 3120 tokens. Claude Code estimates $6.50. This is not a bill.\n"), "{shown}");
    assert_eq!(calls(&home), ["claude --version", "claude auth status"]);
}

#[test]
fn reviewers_that_call_their_findings_the_same_give_one_finding_with_all_agents() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    fs::create_dir_all(home.dir().join("stub")).unwrap_or_else(|error| panic!("{error}"));
    fs::write(home.dir().join("stub/same"), "A=B=C=D").unwrap_or_else(|error| panic!("{error}"));
    let (exit, shown) = terminal(&home, &["ask", QUESTION, "--format", "review"]);
    assert_eq!(exit, 0, "{shown}");
    let count = "\n1 finding, from 4 texts. The heaviest: A=B=C=D 9.0.\nA=B=C=D (agents: ";
    let names = shown
        .split_once(count)
        .and_then(|(_, rest)| rest.split_once("):\n> "))
        .unwrap_or_else(|| panic!("{shown}"))
        .0;
    // The order of the entries is the order in which the agents answered.
    let mut names: Vec<_> = names.split(", ").collect();
    names.sort_unstable();
    assert_eq!(names, ["s1", "s2", "s3", "s4"], "{shown}");
    let said =
        "\nMore than half of the votes say that joined texts are the same.\nDetails: hall result ";
    let talk = shown
        .split_once(said)
        .and_then(|(_, rest)| rest.split_once(" --details\n"))
        .unwrap_or_else(|| panic!("{shown}"))
        .0;
    let out = output(
        home.command(&["result", talk, "--details"])
            .stdin(Stdio::null()),
    );
    let details = text(&out.stdout);
    let votes = "\nA=B=C=D: 4 of 4 votes say that these are the same.\n";
    assert!(details.contains(votes), "{details}");
    for letter in ["A", "B", "C", "D"] {
        assert!(
            details.contains(&format!("\nFINDING {letter}\n")),
            "{details}"
        );
    }
    assert_eq!(
        details.matches("read page 1 of the plan").count(),
        12,
        "{details}"
    );
}

#[test]
fn the_log_shows_the_real_cap_and_the_folder_choice() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let (exit, shown) = terminal(&home, &["ask", QUESTION, "--starts", "1", "--details"]);
    assert_eq!(exit, 1, "{shown}");
    let mut lines = shown.lines();
    assert_eq!(lines.next(), Some("Checking claude."), "{shown}");
    let talk = lines.next().unwrap();
    assert!(talk.starts_with("Talk t"), "{shown}");
    assert!(
        talk.ends_with(
            ", decision: the agents choose one option. For other formats, run hall format."
        ),
        "{shown}"
    );
    assert_eq!(
        lines.next(),
        Some("5 agents (claude default). About 30 starts, at most 1. Ctrl-C stops them.")
    );
    assert_eq!(
        lines.next(),
        Some("These starts can count against your Claude plan.")
    );
    assert!(
        shown.contains("\nThe agents get no folder.\nAdd --dir . to let them read this one.\n"),
        "{shown}"
    );
    assert!(shown.contains("\nStarts: 1 of 1.\n"), "{shown}");
    assert_eq!(starts(&home), 1);
}

#[test]
fn ask_with_dir_lets_claude_agents_work_in_that_folder() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let folder = home.dir().join("material");
    fs::create_dir(&folder).unwrap();
    let folder = folder.to_str().unwrap();
    let (exit, shown) = terminal(&home, &["ask", QUESTION, "--dir", folder, "--starts", "1"]);
    assert_eq!(exit, 1, "{shown}");
    let line = format!("\nThey see your question and can read this folder: {folder}\n");
    assert!(shown.contains(&line), "{shown}");
    assert_eq!(starts(&home), 1);
    for start in fs::read_dir(home.dir().join("stub")).unwrap() {
        let start = start.unwrap().path();
        if start.is_dir() {
            let args = fs::read_to_string(start.join("args")).unwrap();
            assert!(args.starts_with("claude\n"), "{args}");
            let work = fs::read_to_string(start.join("folder")).unwrap();
            assert_eq!(work.trim_end(), folder);
        }
    }
}

#[cfg(debug_assertions)]
const BOTH: [&str; 4] = ["--claude", "default=3", "--codex", "default=2"];

#[cfg(debug_assertions)]
fn switch(home: &Home, name: &str) {
    fs::write(home.dir().join("stub").join(name), "").unwrap_or_else(|error| panic!("{error}"));
}

/// The talk that a screen in the log form names.
#[cfg(debug_assertions)]
fn log_talk(shown: &str) -> &str {
    shown
        .split_once("\nTalk ")
        .and_then(|(_, rest)| rest.split_once(','))
        .unwrap_or_else(|| panic!("No talk: {shown}"))
        .0
}

#[cfg(debug_assertions)]
#[test]
fn ask_goes_on_without_one_agent_of_five_and_the_result_says_that_it_is_absent() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    switch(&home, "fail-s2");
    let (exit, shown) = agent(&home, &["ask", QUESTION, FIVE[0], FIVE[1]]);
    assert_eq!(exit, 0, "{shown}");
    assert!(
        shown
            .contains("\ns2 gave no answer after 3 tries. This step goes on with 4 of 5 agents.\n"),
        "{shown}"
    );
    assert!(!shown.contains("No agent of"), "{shown}");
    let (exit, result) = terminal(&home, &["result", log_talk(&shown)]);
    assert_eq!(exit, 0, "{result}");
    assert!(result.contains("4 of 5 agents voted."), "{result}");
    let (exit, details) = terminal(&home, &["result", log_talk(&shown), "--details"]);
    assert_eq!(exit, 0, "{details}");
    for line in [
        "No answer in step 1 (facts): s2. The lead saved this for s2.\n",
        "No answer in step 5 (last vote): s2.\n",
    ] {
        assert!(details.contains(line), "{details}");
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_person_reads_one_line_for_an_agent_that_the_talk_goes_on_without() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    switch(&home, "fail-s2");
    let (exit, shown) = terminal(&home, &["ask", QUESTION]);
    assert_eq!(exit, 0, "{shown}");
    assert!(
        shown.contains("\nThis step goes on without Agent 2, with 4 of 5 agents.\n"),
        "{shown}"
    );
    assert_eq!(
        shown.matches("Agent 2 gave no answer").count(),
        1,
        "{shown}"
    );
    assert!(shown.contains("4 of 5 answered. "), "{shown}");
    assert!(shown.contains("4 of 5 agents voted."), "{shown}");
}

#[cfg(debug_assertions)]
#[test]
fn ask_goes_on_if_most_agents_answered_and_one_program_gave_nothing() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    switch(&home, "fail-s4");
    switch(&home, "fail-s5");
    let mut args = vec!["ask", QUESTION];
    args.extend(BOTH);
    let (exit, shown) = agent(&home, &args);
    assert_eq!(exit, 0, "{shown}");
    // Either seat can fail its last try first.
    for seat in ["s4", "s5"] {
        let line = format!("\n{seat} gave no answer after 3 tries. This step goes on with ");
        assert!(shown.contains(&line), "{shown}");
    }
    for left in ["4 of 5 agents.\n", "3 of 5 agents.\n"] {
        assert!(
            shown.contains(&format!("This step goes on with {left}")),
            "{shown}"
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn ask_stops_if_three_of_five_agents_give_no_answer() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    for name in ["fail-s3", "fail-s4", "fail-s5"] {
        switch(&home, name);
    }
    let (exit, shown) = agent(&home, &["ask", QUESTION, FIVE[0], FIVE[1]]);
    assert_eq!(exit, 1, "{shown}");
    let talk = log_talk(&shown);
    assert!(
        shown.contains(&format!(
            "\nNo answer after 3 tries: s3, s4, s5.\n\
2 of 5 agents answered this step. The hall goes on by itself only if more than half answer.\n\
{talk} is open, and nothing saved is lost.\n\
Step 1 (facts) ends in "
        )),
        "{shown}"
    );
    assert!(!shown.contains("No agent of"), "{shown}");
    assert!(!shown.contains("hall silent"), "{shown}");
    assert!(!shown.contains("goes on with"), "{shown}");

    let (exit, shown) = terminal(&home, &["ask", QUESTION]);
    assert_eq!(exit, 1, "{shown}");
    assert!(
        shown.contains("\n2 of 5 agents answered this step. The hall goes on by itself only if more than half answer.\nThe answers so far count for the next "),
        "{shown}"
    );
    assert!(
        shown.contains("\nAfter that, the question can start from zero.\n"),
        "{shown}"
    );
    assert!(!shown.contains("can not work"), "{shown}");
}

#[cfg(debug_assertions)]
#[test]
fn ask_stops_at_exactly_half_and_the_named_commands_let_the_step_go_on() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let broken = ["s4", "s5", "s6"];
    for seat in broken {
        switch(&home, &format!("fail-{seat}"));
    }
    let args = ["ask", QUESTION, "--claude", "default=6"];
    let (exit, shown) = terminal(&home, &args);
    assert_eq!(exit, 1, "{shown}");
    let talk = shown
        .split_once("\nhall silent ")
        .and_then(|(_, rest)| rest.split_once(' '))
        .unwrap_or_else(|| panic!("No command: {shown}"))
        .0;
    assert!(
        shown.contains(&format!(
            "\n3 of 6 agents answered this step. The hall goes on by itself only if more than half answer.\n\
To let this step go on without the others, run these commands, then run the same command again:\n\
hall silent {talk} s4\nhall silent {talk} s5\nhall silent {talk} s6\n"
        )),
        "{shown}"
    );
    for seat in broken {
        let (exit, saved) = terminal(&home, &["silent", talk, seat]);
        assert_eq!(exit, 0, "{saved}");
        fs::remove_file(home.dir().join(format!("stub/fail-{seat}"))).unwrap();
    }
    let (exit, shown) = terminal(&home, &args);
    assert_eq!(exit, 0, "{shown}");
    assert_eq!(talk_count(&home), 1);
}

#[cfg(debug_assertions)]
#[test]
fn ask_keeps_its_own_text_if_another_seat_has_a_refused_answer() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    switch(&home, "junk-s3");
    switch(&home, "fail-s4");
    switch(&home, "fail-s5");
    let mut args = vec!["ask", QUESTION];
    args.extend(BOTH);
    let (exit, shown) = agent(&home, &args);
    assert_eq!(exit, 1, "{shown}");
    assert!(
        shown
            .contains("\nNo agent of codex could work: s4, s5.\n2 of 5 agents answered this step."),
        "{shown}"
    );
    assert!(!shown.contains("No agent of claude"), "{shown}");
    assert!(!shown.contains("without these seats"), "{shown}");
}

/// The text of a screen between two marks.
#[cfg(debug_assertions)]
fn between<'a>(shown: &'a str, start: &str, end: &str) -> &'a str {
    shown
        .split_once(end)
        .and_then(|(head, _)| head.rsplit_once(start))
        .unwrap_or_else(|| panic!("No {start:?} and {end:?}: {shown}"))
        .1
}

/// All objections are against one option, so only its author owes a reply in round 2.
#[cfg(debug_assertions)]
#[test]
fn ask_goes_on_without_the_one_agent_that_owes_a_reply_in_a_later_round() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    switch(&home, "fail-reply");
    let (exit, shown) = agent(&home, &["ask", QUESTION, FIVE[0], FIVE[1]]);
    assert_eq!(exit, 0, "{shown}");
    let seat = between(
        &shown,
        "\n",
        " gave no answer after 3 tries. This round goes on without it.\n",
    );
    let number = seat.trim_start_matches('s');
    assert!(!shown.contains("No agent of"), "{shown}");
    assert!(!shown.contains("of 1 agent"), "{shown}");

    let (exit, result) = terminal(&home, &["result", log_talk(&shown)]);
    assert_eq!(exit, 0, "{result}");
    assert!(result.contains("5 of 5 agents voted."), "{result}");
    let line = format!("\nAgent {number} gave no answer in objections, round 2 of 2.\n");
    assert!(result.contains(&line), "{result}");
    let (exit, details) = terminal(&home, &["result", log_talk(&shown), "--details"]);
    assert_eq!(exit, 0, "{details}");
    let line = format!(
        "No answer in step 4 (objections, round 2 of 2): {seat}. The lead saved this for {seat}.\n"
    );
    assert!(details.contains(&line), "{details}");
}

#[cfg(debug_assertions)]
#[test]
fn a_person_reads_which_agent_a_later_round_goes_on_without() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    switch(&home, "fail-reply");
    let (exit, shown) = terminal(&home, &["ask", QUESTION]);
    assert_eq!(exit, 0, "{shown}");
    let number = between(
        &shown,
        "\nAgent ",
        " gave no answer in objections, round 2 of 2.\n",
    );
    let line = format!("\nThis round goes on without Agent {number}.\n");
    assert!(shown.contains(&line), "{shown}");
}

/// Each agent objects to another option, so all five owe a reply in round 2.
#[cfg(debug_assertions)]
#[test]
fn ask_stops_if_all_agents_give_no_answer_in_a_later_round() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    switch(&home, "fail-reply");
    fs::write(home.dir().join("stub/spread"), "ABCDE").unwrap();
    let count = "5 of 5 agents gave no answer in this round. \
The hall goes on by itself only if fewer than half of all agents gave none.\n";
    let (exit, shown) = agent(&home, &["ask", QUESTION, FIVE[0], FIVE[1]]);
    assert_eq!(exit, 1, "{shown}");
    let talk = log_talk(&shown);
    assert!(
        shown.contains(&format!(
            "\nNo agent of claude could work: s1, s2, s3, s4, s5.\n{count}{talk} is open, and nothing saved is lost.\n\
To let this round go on without these agents, run these commands, then run the same command again:\n\
hall silent {talk} s1\n"
        )),
        "{shown}"
    );
    assert!(!shown.contains("goes on without it"), "{shown}");

    let (exit, shown) = terminal(&home, &["ask", QUESTION]);
    assert_eq!(exit, 1, "{shown}");
    assert!(shown.contains(&format!("\n{count}")), "{shown}");
}

/// Two of four agents owe a reply. That is half of the talk, and two agents were not asked.
#[cfg(debug_assertions)]
#[test]
fn ask_stops_at_half_of_all_agents_in_a_later_round_and_names_the_way_out() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    switch(&home, "fail-reply");
    fs::write(home.dir().join("stub/spread"), "ABAB").unwrap();
    let args = ["ask", QUESTION, "--claude", "default=4"];
    let (exit, shown) = agent(&home, &args);
    assert_eq!(exit, 1, "{shown}");
    let talk = log_talk(&shown);
    let seats = between(
        &shown,
        "\nNo answer after 3 tries: ",
        ".\n2 of 4 agents gave no answer in this round. \
The hall goes on by itself only if fewer than half of all agents gave none.\n",
    );
    assert!(!shown.contains("No agent of"), "{shown}");
    let seats: Vec<_> = seats.split(", ").collect();
    assert_eq!(seats.len(), 2, "{shown}");
    for seat in seats {
        let line = format!("\nhall silent {talk} {seat}\n");
        assert!(shown.contains(&line), "{shown}");
        let (exit, saved) = terminal(&home, &["silent", talk, seat]);
        assert_eq!(exit, 0, "{saved}");
    }
    let (exit, shown) = terminal(&home, &args);
    assert_eq!(exit, 0, "{shown}");
    assert_eq!(talk_count(&home), 1);
}

#[cfg(debug_assertions)]
#[test]
fn run_still_ends_if_one_agent_of_five_gives_no_answer() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let id = open_for_ruling(&home, QUESTION);
    switch(&home, "fail-s2");
    let (exit, shown) = terminal(&home, &["run", &id, "--claude", "default=5"]);
    assert_eq!(exit, 1, "{shown}");
    assert!(
        shown.contains(&format!(
            "\nNo agent of claude could work: s2.\n{id} is open, and nothing saved is lost.\n"
        )),
        "{shown}"
    );
    assert!(
        shown.contains(&format!("\nhall silent {id} s2\n")),
        "{shown}"
    );
    assert!(!shown.contains("goes on with"), "{shown}");
}

#[cfg(debug_assertions)]
#[test]
fn a_program_limit_marks_the_program_text_and_names_the_step_limit() {
    let report = format!(
        "Program limit.\nStopped. Nothing started.\u{1b}\u{202e}{}",
        "A".repeat(400)
    );
    for flags in [&[][..], &["--details"][..]] {
        let home = Home::new();
        ask::stand_ins(&home);
        let _server = home.stop_on_drop();
        fs::write(
            home.dir().join("stub/fail-score"),
            serde_json::json!({
                "type":"result", "is_error":true, "result":report
            })
            .to_string(),
        )
        .unwrap();
        let mut args = vec!["ask", QUESTION];
        args.extend(flags);
        let (exit, shown) = terminal(&home, &args);
        assert_eq!(exit, 1, "{shown}");
        assert_eq!(starts(&home), 25);
        assert_eq!(talk_count(&home), 1);
        assert!(!shown.contains("hall silent"), "{shown}");
        let quoted: Vec<_> = shown
            .lines()
            .filter(|line| line.starts_with("> "))
            .collect();
        assert!(quoted.len() >= 3, "{shown}");
        assert!(quoted.iter().all(|line| line.chars().count() <= 78));
        assert!(
            quoted[0].contains("Program limit.\\u{a}Stopped. Nothing started."),
            "{shown}"
        );
        assert!(
            !shown
                .lines()
                .any(|line| line == "Stopped. Nothing started.")
        );
        if flags.is_empty() {
            assert!(
                shown.contains("gave no answer in 3 tries. Its program reports:"),
                "{shown}"
            );
            assert_eq!(shown.matches("for the same reason.").count(), 4, "{shown}");
            assert!(
                shown.contains("The answers so far count for the next "),
                "{shown}"
            );
            assert!(
                shown.contains(
                    "If claude can not work again until then, the question can start from zero."
                ),
                "{shown}"
            );
        } else {
            assert!(shown.contains("Step 3 (first vote) ends in "), "{shown}");
            assert!(
                shown.contains("Later the talk can end with no result."),
                "{shown}"
            );
        }
    }
}

#[test]
fn a_draw_and_too_few_votes_end_with_totals_but_only_too_few_suggests_a_new_talk() {
    for (flag, message) in [
        ("draw", "No single answer: 2 options are equal"),
        (
            "fail-last",
            "No answer. Only 2 of 5 agents voted, and 3 are necessary.",
        ),
    ] {
        let home = Home::new();
        ask::stand_ins(&home);
        let _server = home.stop_on_drop();
        fs::write(home.dir().join(format!("stub/{flag}")), "").unwrap();
        let (exit, shown) = terminal(&home, &["ask", QUESTION]);
        assert_eq!(exit, 0, "{shown}");
        assert!(shown.contains(message), "{shown}");
        assert_eq!(shown.contains("To try again, run hall ask with the same question. It is a new question then, with about 30 new starts."), flag == "fail-last", "{shown}");
        assert!(
            shown
                .lines()
                .last()
                .unwrap()
                .starts_with("The agents started "),
            "{shown}"
        );
    }
}

/// The agents that `stub/hold-score` holds at their vote.
fn waiting_agents(home: &Home) -> Vec<Pid> {
    fs::read_dir(home.dir().join("stub"))
        .unwrap_or_else(|error| panic!("{error}"))
        .flatten()
        .filter(|entry| entry.path().join("ready").is_file())
        .filter_map(|entry| Pid::from_raw(entry.file_name().to_str()?.parse().ok()?))
        .collect()
}

#[test]
fn a_talk_goes_on_when_its_program_file_is_replaced_and_gone() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let dir = home.dir();
    // Copies stand for the installed program and its update, so the build output stays.
    let program = dir.join("hall");
    let update = dir.join("update");
    for path in [&program, &update] {
        fs::copy(env!("CARGO_BIN_EXE_hall"), path).unwrap_or_else(|error| panic!("{error}"));
    }
    fs::write(dir.join("stub/hold-score"), "").unwrap_or_else(|error| panic!("{error}"));
    let mut command = Command::new(&program);
    ask::environment(&home, &mut command);
    command
        .args(["ask", QUESTION, FIVE[0], FIVE[1]])
        .env("AI_AGENT", "")
        .env("HALL_TEST_AGENT_MS", "25000");
    let run = Capture::start(&mut command, Stdio::piped());
    assert!(support::wait_within(
        Duration::from_secs(10),
        || waiting_agents(&home).len() == 5
    ));
    let server = home.server_pid();
    assert!(server.is_some());

    fs::rename(&update, &program).unwrap_or_else(|error| panic!("{error}"));
    fs::remove_file(&program).unwrap_or_else(|error| panic!("{error}"));
    fs::write(dir.join("stub/go"), "").unwrap_or_else(|error| panic!("{error}"));

    let out = run.wait();
    let shown = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{shown}");
    assert_eq!(home.server_pid(), server);
    let talk = shown
        .lines()
        .find_map(|line| {
            line.strip_prefix("Talk ")?
                .split_once(',')
                .map(|(id, _)| id)
        })
        .unwrap_or_else(|| panic!("{shown}"));
    let result = home.run(&["result", talk]);
    assert!(result.status.success(), "{}", text(&result.stderr));
    assert!(
        shown.ends_with(text(&result.stdout)),
        "the runner did not end with the saved result:\n{shown}"
    );
}

#[test]
fn signals_end_the_agents_and_name_the_time_to_go_on() {
    for signal in [Signal::INT, Signal::TERM, Signal::HUP] {
        let home = Home::new();
        ask::stand_ins(&home);
        let _server = home.stop_on_drop();
        let dir = home.dir();
        fs::write(dir.join("stub/hold-score"), "").unwrap();
        let mut args = vec!["ask", QUESTION];
        if signal == Signal::TERM {
            args.push("--details");
        }
        let run = Capture::start(
            ask::terminal(&home, &args).env("HALL_TEST_AGENT_MS", "25000"),
            Stdio::piped(),
        );
        assert!(support::wait_within(
            Duration::from_secs(10),
            || waiting_agents(&home).len() == 5
        ));
        let agents = waiting_agents(&home);
        let starter = fs::read_to_string(dir.join("ask.pid")).unwrap();
        kill_process(
            Pid::from_raw(starter.trim().parse().unwrap()).unwrap(),
            signal,
        )
        .unwrap();
        assert!(support::wait_within(Duration::from_secs(10), || agents
            .iter()
            .all(|&pid| test_kill_process(pid).is_err())));
        let out = run.wait();
        let shown = text(&out.stdout).replace('\r', "");
        assert_eq!(out.status.code(), Some(1), "{shown}");
        assert!(shown.contains("Stopped. 5 agents ended."), "{shown}");
        let talks = json(&home, &["watch", "--json"]);
        assert_eq!(talk_count(&home), 1);
        assert_eq!(talks["exit"], 0, "{talks}");
        let db = rusqlite::Connection::open(home.path.join("hall.db")).unwrap();
        let n: i64 = db
            .query_row(
                "SELECT count(DISTINCT seat) FROM entry WHERE step=2 AND act='say'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(n, 5);
        if signal == Signal::TERM {
            assert!(shown.contains("Step 3 (first vote) ends in "), "{shown}");
        } else {
            assert!(
                shown.contains("The answers so far count for the next "),
                "{shown}"
            );
            assert!(
                shown.contains("After that, the question can start from zero."),
                "{shown}"
            );
            assert!(
                shown
                    .lines()
                    .last()
                    .unwrap()
                    .contains("1200 tokens without 5 starts."),
                "{shown}"
            );
        }
    }
}

/// Set what a stand-in does for one call of the sign-in check, before its usual answer.
fn sign(home: &Home, call: &str, script: &str) {
    fs::write(home.dir().join("sign").join(call), script).unwrap_or_else(|error| panic!("{error}"));
}

fn absent(home: &Home, program: &str) {
    fs::remove_file(home.dir().join("bin").join(program)).unwrap_or_else(|error| panic!("{error}"));
}

/// The calls of the check and of the version, in their order.
fn calls(home: &Home) -> Vec<String> {
    fs::read_to_string(home.dir().join("calls"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

const SIGNED_OUT: &str = "echo '{\"loggedIn\":false}'; exit 1";

/// The refusal where no person would read that the hall took Codex.
const NOT_SEEN: &str = "An agent program of this command is not ready. No talk opened.\n\
claude: not signed in. Run: claude auth login\n\
Or, to use Codex, add --codex default=5 to the same command. Codex agents can read the files on this computer.";

#[test]
fn with_no_program_ready_ask_opens_nothing_and_names_each_repair() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    sign(&home, "claude-auth", SIGNED_OUT);
    absent(&home, "codex");
    let repairs = "claude: not signed in. Run: claude auth login\n\
codex: not found in PATH. Install it: npm install -g @openai/codex\n";
    let (exit, shown) = terminal(&home, &["ask", QUESTION]);
    assert_eq!(exit, 2, "{shown}");
    assert_eq!(
        shown,
        format!(
            "Checking claude.\nChecking codex.\nNo agent program is ready. Nothing started.\n{repairs}\
You need only one of them. Then run the same command again.\n"
        )
    );
    let log = format!("No agent program is ready. No talk opened.\n{repairs}");
    let (exit, shown) = terminal(&home, &["ask", QUESTION, "--details"]);
    assert_eq!(exit, 2, "{shown}");
    assert_eq!(shown, format!("Checking claude.\nChecking codex.\n{log}"));
    let reply = json(&home, &["ask", QUESTION, "--json"]);
    assert_eq!(reply["exit"], 2, "{reply}");
    assert_eq!(reply["text"], NOT_SEEN);
    assert!(!home.path.exists(), "no home, no socket and no talk");
    assert_eq!(starts(&home), 0);

    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    absent(&home, "claude");
    sign(&home, "codex-login", "exit 1");
    let (exit, shown) = terminal(&home, &["ask", QUESTION, "--details"]);
    assert_eq!(exit, 2, "{shown}");
    assert!(
        shown.ends_with(
            "claude: not found in PATH. Install it: npm install -g @anthropic-ai/claude-code\n\
codex: not signed in. Run: codex login\n"
        ),
        "{shown}"
    );
    assert!(!home.path.exists());
}

#[test]
fn a_named_program_that_is_not_ready_stops_all() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    sign(&home, "codex-login", "exit 1");
    let both = [
        "ask",
        QUESTION,
        "--claude",
        "default=3",
        "--codex",
        "default=2",
    ];
    let (exit, shown) = terminal(&home, &both);
    assert_eq!(exit, 2, "{shown}");
    assert_eq!(
        shown,
        "Checking claude.\nChecking codex.\n\
An agent program of this command is not ready. Nothing started.\n\
codex: not signed in. Run: codex login\n\
Then run the same command again.\n"
    );
    sign(&home, "claude-auth", SIGNED_OUT);
    fs::remove_file(home.dir().join("sign/codex-login")).unwrap();
    fs::remove_file(home.dir().join("calls")).unwrap();
    let (exit, shown) = terminal(&home, &["ask", QUESTION, "--no-codex", "--details"]);
    assert_eq!(exit, 2, "{shown}");
    assert_eq!(
        shown,
        "Checking claude.\n\
An agent program of this command is not ready. No talk opened.\n\
claude: not signed in. Run: claude auth login\n"
    );
    assert_eq!(calls(&home), ["claude --version", "claude auth status"]);
    assert!(!home.path.exists());
}

#[test]
fn only_codex_ready_starts_five_codex_agents_with_no_flag() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    sign(&home, "claude-auth", SIGNED_OUT);
    let (exit, shown) = terminal(&home, &["ask", QUESTION]);
    assert_eq!(exit, 0, "{shown}");
    assert!(
        shown.starts_with(
            "Checking claude.\nChecking codex.\n\
5 Codex agents answer this together. They start about 30 times on your ChatGPT plan or API key, at most 60. Ctrl-C stops them.\n\
Codex agents can read the files on this computer.\n\
The agents collect facts.\n\
5 of 5 answered. The agents collect options.\n"
        ),
        "{shown}"
    );
    assert!(shown.contains("\nAnswer:\n> "), "{shown}");
    assert!(shown.ends_with("Codex gives no price.\n"), "{shown}");
    for start in fs::read_dir(home.dir().join("stub")).unwrap() {
        let start = start.unwrap().path();
        if start.is_dir() {
            let args = fs::read_to_string(start.join("args")).unwrap();
            assert!(args.starts_with("codex\n"), "{args}");
        }
    }
}

#[test]
fn with_json_or_a_redirected_output_ask_takes_no_codex_by_itself() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    sign(&home, "claude-auth", SIGNED_OUT);
    let reply = json(&home, &["ask", QUESTION, "--json"]);
    assert_eq!(reply["exit"], 2, "{reply}");
    assert_eq!(reply["text"], NOT_SEEN);
    let file = home.dir().join("output");
    let (exit, shown) =
        ran(ask::terminal(&home, &["ask", QUESTION]).env("HALL_TEST_OUTPUT", &file));
    assert_eq!(exit, 2, "{shown}");
    assert_eq!(shown, format!("{NOT_SEEN}\n"));
    assert_eq!(fs::read_to_string(&file).unwrap(), "Checking claude.\n");
    assert!(!home.path.exists(), "no home, no socket and no talk");
    assert_eq!(starts(&home), 0);
    let claude = ["claude --version", "claude auth status"];
    assert_eq!(calls(&home), [claude, claude].concat());
}

#[test]
fn an_old_or_absent_claude_gives_codex_the_talk_in_each_form() {
    for claude in ["old", "absent"] {
        let home = Home::new();
        ask::stand_ins(&home);
        let _server = home.stop_on_drop();
        if claude == "old" {
            sign(
                &home,
                "claude-version",
                "echo '2.1.200 (Claude Code)'; exit 0",
            );
        } else {
            absent(&home, "claude");
        }
        sign(&home, "codex-login", "exit 3");
        let folder = home.dir().join("material");
        fs::create_dir(&folder).unwrap();
        let folder = folder.to_str().unwrap();
        let (exit, shown) = terminal(&home, &["ask", QUESTION, "--dir", folder, "--starts", "1"]);
        assert_eq!(exit, 1, "{shown}");
        assert!(
            shown.starts_with(
                "Checking claude.\nChecking codex.\n\
5 Codex agents answer this together. They start about 30 times, at most 1. Ctrl-C stops them.\n\
The sign-in of codex is not known. The starts can fail, or cost money on your plan or key.\n\
Codex agents can read the files on this computer.\n"
            ),
            "{shown}"
        );
        let (exit, shown) = terminal(&home, &["ask", QUESTION, "--details", "--starts", "1"]);
        assert_eq!(exit, 1, "{shown}");
        assert!(
            shown.contains(
                "\n5 agents (codex default). At most 1 starts, 1 used. Ctrl-C stops them.\n\
The sign-in of codex is not known. The starts can fail, or cost money on your plan or key.\n\
The text of this talk goes to: OpenAI.\n"
            ),
            "{shown}"
        );
        // The command that goes on names the program that is ready.
        let (exit, shown) = terminal(&home, &["ask", QUESTION, "--format", "review"]);
        assert_eq!(exit, 2, "{shown}");
        assert!(
            shown.contains("\nTo go on with it, run: hall ask \"the same question\" --format decision --codex default=5\n"),
            "{shown}"
        );
    }
}

#[test]
fn the_check_is_named_before_it_ends() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    sign(
        &home,
        "claude-version",
        "touch \"$HOME/held\"; i=0; until [ -e \"$HOME/go\" ] || [ \"$i\" -ge 400 ]; do sleep 0.05; i=$((i+1)); done",
    );
    let dir = home.dir();
    let run = support::Runner::new(
        &mut ask::terminal(&home, &["ask", QUESTION, "--starts", "1"]),
        &dir,
    );
    assert!(support::wait_within(Duration::from_secs(4), || {
        dir.join("held").exists() && run.text().contains("Checking claude.")
    }));
    assert_eq!(calls(&home), ["claude --version"], "the check still runs");
    fs::write(dir.join("go"), "").unwrap();
    assert_eq!(run.end().0, Some(1));
}

fn alive(home: &Home, file: &str) -> bool {
    let pid = fs::read_to_string(home.dir().join(file))
        .ok()
        .and_then(|text| Pid::from_raw(text.trim().parse().ok()?))
        .unwrap_or_else(|| panic!("No process id in {file}."));
    test_kill_process(pid).is_ok()
}

/// A call that names itself and its child, and then does not end.
const HANG: &str =
    "echo $$ >\"$HOME/pid\"; sleep 60 & echo $! >\"$HOME/child\"; touch \"$HOME/held\"; wait";

#[test]
fn a_signal_during_the_check_opens_no_talk_and_ends_its_program() {
    for (signal, flags, line) in [
        (Signal::INT, &[][..], "Stopped. Nothing started."),
        (Signal::TERM, &["--details"][..], "Stopped. No talk opened."),
    ] {
        let home = Home::new();
        ask::stand_ins(&home);
        let _server = home.stop_on_drop();
        sign(&home, "claude-auth", HANG);
        let mut args = vec!["ask", QUESTION];
        args.extend(flags);
        let run = Capture::start(&mut ask::terminal(&home, &args), Stdio::piped());
        let dir = home.dir();
        assert!(support::wait_within(Duration::from_secs(4), || dir
            .join("held")
            .exists()));
        let starter = fs::read_to_string(dir.join("ask.pid")).unwrap();
        let starter = Pid::from_raw(starter.trim().parse().unwrap()).unwrap();
        let sent = Instant::now();
        kill_process(starter, signal).unwrap();
        let out = run.wait();
        let time = sent.elapsed();
        let shown = text(&out.stdout).replace('\r', "");
        assert_eq!(out.status.code(), Some(1), "{shown}");
        assert_eq!(shown, format!("Checking claude.\n{line}\n"));
        // Before the 5 s limit of the call: the signal ended it.
        assert!(time < Duration::from_secs(4), "{time:?}");
        assert!(support::wait_within(Duration::from_secs(4), || {
            !alive(&home, "pid") && !alive(&home, "child")
        }));
        assert!(!home.path.exists(), "no home and no talk");
        assert_eq!(starts(&home), 0);
    }
}

#[test]
fn a_signal_while_the_talk_opens_ends_with_stopped_not_with_the_fault() {
    thread::scope(|scope| {
        for (flags, line) in [
            (&[][..], "Stopped."),
            (
                &["--details"][..],
                "Stopped. Nothing saved is lost. Run the same command again.",
            ),
        ] {
            scope.spawn(move || {
                let home = Home::new();
                ask::stand_ins(&home);
                let _server = home.stop_on_drop();
                let listener = listen(&home);
                let mut args = vec!["ask", QUESTION];
                args.extend(flags);
                let run = Capture::start(&mut ask::terminal(&home, &args), Stdio::piped());
                let mut socket = accept_within(&listener);
                let starter = fs::read_to_string(home.dir().join("ask.pid")).unwrap();
                let starter = Pid::from_raw(starter.trim().parse().unwrap()).unwrap();
                kill_process(starter, Signal::INT).unwrap();
                // The client asks again for some seconds before it gives up, so it takes the
                // signal long before the fault.
                socket.write_all(b"not a greeting\n").unwrap();
                let out = run.wait();
                let shown = text(&out.stdout).replace('\r', "");
                assert_eq!(out.status.code(), Some(1), "{shown}");
                assert_eq!(shown, format!("Checking claude.\n{line}\n"));
                assert_eq!(starts(&home), 0);
            });
        }
    });
}

const KEY: &str = "invented-key-4815162342";

#[test]
fn nothing_that_a_checked_program_prints_is_shown_or_saved() {
    fn saved(folder: &std::path::Path) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                saved(&path);
            } else if path.is_file() {
                let bytes = fs::read(&path).unwrap();
                assert!(
                    !bytes.windows(KEY.len()).any(|part| part == KEY.as_bytes()),
                    "{}",
                    path.display()
                );
            }
        }
    }
    let both = [
        "ask",
        QUESTION,
        "--claude",
        "default=3",
        "--codex",
        "default=2",
        "--starts",
        "1",
    ];
    let print = format!("echo {KEY}; echo {KEY} >&2");
    let auth = |logged_in: bool, exit: u8| {
        format!(
            "echo '{{\"loggedIn\":{logged_in},\"authMethod\":\"{KEY}\",\"email\":\"{KEY}\"}}'; echo {KEY} >&2; exit {exit}"
        )
    };
    for (exit, calls) in [
        (
            1,
            [
                ("claude-version", format!("echo {KEY} >&2")),
                ("claude-auth", auth(true, 0)),
                ("codex-login", format!("{print}; exit 0")),
            ],
        ),
        (
            1,
            [
                ("claude-version", format!("{print}; exit 1")),
                ("claude-auth", auth(true, 1)),
                ("codex-login", format!("{print}; exit 2")),
            ],
        ),
        (
            2,
            [
                ("claude-version", format!("echo {KEY} >&2")),
                ("claude-auth", auth(false, 1)),
                ("codex-login", format!("{print}; exit 1")),
            ],
        ),
    ] {
        let home = Home::new();
        ask::stand_ins(&home);
        let _server = home.stop_on_drop();
        for (call, script) in calls {
            sign(&home, call, &script);
        }
        for flags in [&[][..], &["--details"][..], &["--json"][..]] {
            let mut args = both.to_vec();
            args.extend(flags);
            let (code, shown) = terminal(&home, &args);
            assert_eq!(code, exit, "{shown}");
            assert!(!shown.contains(KEY), "{shown}");
        }
        if home.path.exists() {
            saved(&home.path);
        }
    }
}

#[test]
fn each_check_runs_in_its_own_empty_private_folder_that_goes_away() {
    let record =
        "{ pwd -P; ls -A | wc -l | tr -d ' '; ls -ld . | cut -c1-10; } >>\"$HOME/folders\"";
    for ready in [true, false] {
        let home = Home::new();
        ask::stand_ins(&home);
        let _server = home.stop_on_drop();
        for call in ["claude-version", "claude-auth", "codex-login"] {
            sign(&home, call, record);
        }
        if !ready {
            sign(&home, "claude-auth", &format!("{record}; {SIGNED_OUT}"));
            sign(&home, "codex-login", &format!("{record}; exit 1"));
        }
        let caller = home.dir().join("caller");
        fs::create_dir(&caller).unwrap();
        let mut cmd = ask::terminal(&home, &["ask", QUESTION, "--starts", "1", "--no-codex"]);
        if !ready {
            cmd = ask::terminal(&home, &["ask", QUESTION]);
        }
        let out = output(cmd.current_dir(&caller));
        assert_eq!(out.status.code(), Some(if ready { 1 } else { 2 }));
        assert_eq!(home.path.exists(), ready);
        let folders = fs::read_to_string(home.dir().join("folders")).unwrap();
        let lines: Vec<_> = folders.lines().collect();
        let each: Vec<_> = lines.chunks(3).collect();
        assert_eq!(each.len(), if ready { 2 } else { 3 }, "{folders}");
        for (i, call) in each.iter().enumerate() {
            assert_ne!(std::path::Path::new(call[0]), caller);
            assert_eq!(call[1..], ["0", "drwx------"]);
            assert!(!std::path::Path::new(call[0]).exists(), "{folders}");
            assert!(each[..i].iter().all(|other| other[0] != call[0]));
        }
    }
}

#[test]
fn the_version_of_claude_code_decides_whether_it_is_asked_for_its_sign_in() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let unknown = "The sign-in of claude is not known. The starts can fail, or cost money on your plan or key.";
    let plan = "These starts can count against your Claude plan.";
    let args = [
        "ask",
        QUESTION,
        "--claude",
        "default=5",
        "--starts",
        "1",
        "--json",
    ];
    for (version, asked, line) in [
        ("echo '2.1.248 (Claude Code)'; exit 0", false, unknown),
        ("echo '2.1.300 (Claude Code)'; exit 0", false, unknown),
        ("echo '2.1.301 (Claude Code)'; exit 0", true, plan),
        ("echo '10.0.0 (Claude Code)'; exit 0", true, plan),
        ("echo '2.1.301'; exit 0", false, unknown),
        ("echo '2.1 (Claude Code)'; exit 0", false, unknown),
        ("echo 'v2.1.301 (Claude Code)'; exit 0", false, unknown),
        ("echo '2.1.301 (Claude Code)'; exit 1", false, unknown),
    ] {
        sign(&home, "claude-version", version);
        drop(fs::remove_file(home.dir().join("calls")));
        let reply = json(&home, &args);
        assert_eq!(reply["data"]["pays"]["claude"], line, "{version}: {reply}");
        let mut expected = vec!["claude --version"];
        if asked {
            expected.push("claude auth status");
        }
        assert_eq!(calls(&home), expected, "{version}");
    }
    for version in ["2.1.247", "1.9.999"] {
        sign(
            &home,
            "claude-version",
            &format!("echo '{version} (Claude Code)'; exit 0"),
        );
        drop(fs::remove_file(home.dir().join("calls")));
        let reply = json(&home, &args);
        assert_eq!(reply["exit"], 2, "{reply}");
        assert_eq!(
            reply["text"],
            format!(
                "An agent program of this command is not ready. No talk opened.\n\
claude: {version} is too old. The hall needs 2.1.248. Run: claude update"
            )
        );
        assert_eq!(calls(&home), ["claude --version"]);
    }
    // A sign-in that is not known counts as ready, so Codex does not take the place.
    sign(
        &home,
        "claude-version",
        "echo '2.1.300 (Claude Code)'; exit 0",
    );
    drop(fs::remove_file(home.dir().join("calls")));
    let reply = json(&home, &["ask", QUESTION, "--starts", "1", "--json"]);
    assert_eq!(reply["data"]["models"][0]["program"], "claude", "{reply}");
    assert_eq!(calls(&home), ["claude --version"]);
}

#[test]
fn a_check_with_no_clear_result_is_not_known_and_the_hall_goes_on() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let args = [
        "ask",
        QUESTION,
        "--claude",
        "default=3",
        "--codex",
        "default=2",
        "--starts",
        "1",
        "--json",
    ];
    for (claude, codex) in [
        ("echo 'not json'; exit 0", "exit 2"),
        ("echo '{\"loggedIn\":\"false\"}'; exit 0", "exit 127"),
        ("echo '{\"loggedIn\":false}'; exit 2", "kill -TERM $$"),
        ("echo '{\"loggedIn\":false}'; kill -TERM $$", "exit 3"),
        ("echo '[false]'; exit 1", "exit 4"),
    ] {
        sign(&home, "claude-auth", claude);
        sign(&home, "codex-login", codex);
        let reply = json(&home, &args);
        assert_eq!(reply["exit"], 1, "{claude}: {reply}");
        for program in ["claude", "codex"] {
            assert_eq!(
                reply["data"]["pays"][program],
                format!(
                    "The sign-in of {program} is not known. The starts can fail, or cost money on your plan or key."
                ),
                "{claude}: {reply}"
            );
        }
    }
}

#[test]
fn a_check_that_hangs_ends_with_its_group_after_5_s() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    sign(&home, "claude-auth", HANG);
    let began = Instant::now();
    let reply = json(&home, &["ask", QUESTION, "--starts", "1", "--json"]);
    let time = began.elapsed();
    assert!(time >= Duration::from_secs(5), "{time:?}");
    assert!(time < Duration::from_secs(14), "{time:?}");
    assert!(
        reply["data"]["pays"]["claude"]
            .as_str()
            .is_some_and(|line| line.starts_with("The sign-in of claude is not known.")),
        "{reply}"
    );
    assert!(support::wait_within(Duration::from_secs(4), || {
        !alive(&home, "pid") && !alive(&home, "child")
    }));
}

#[test]
fn each_check_gets_only_the_filtered_environment_and_counts_as_no_start() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    for call in ["claude-version", "claude-auth", "codex-login"] {
        sign(
            &home,
            call,
            &format!("env | sed 's/=.*//' >\"$HOME/env-{call}\""),
        );
    }
    let args = [
        "ask",
        QUESTION,
        "--claude",
        "default=3",
        "--codex",
        "default=2",
        "--starts",
        "1",
        "--json",
    ];
    let out = output(
        ask::terminal(&home, &args)
            .env("ANTHROPIC_API_KEY", KEY)
            .env("OPENAI_API_KEY", KEY)
            .env("UNRELATED_MARK", KEY),
    );
    let shown = text(&out.stdout).replace('\r', "");
    let reply: Value = serde_json::from_str(&shown).unwrap_or_else(|_| panic!("{shown}"));
    assert_eq!(reply["data"]["starts"], 1, "{shown}");
    assert_eq!(starts(&home), 1, "a call of the check took the only start");
    for (call, own, other) in [
        ("claude-version", "ANTHROPIC_API_KEY", "OPENAI_API_KEY"),
        ("claude-auth", "ANTHROPIC_API_KEY", "OPENAI_API_KEY"),
        ("codex-login", "OPENAI_API_KEY", "ANTHROPIC_API_KEY"),
    ] {
        let names = fs::read_to_string(home.dir().join(format!("env-{call}"))).unwrap();
        let has = |name: &str| names.lines().any(|line| line == name);
        assert!(has(own) && has("HOME") && has("PATH"), "{call}: {names}");
        for name in [other, "UNRELATED_MARK", "HALL_HOME", "HALL_TEST_AGENT_MS"] {
            assert!(!has(name), "{call}: {names}");
        }
    }
}

#[test]
fn a_person_reads_what_can_pay_before_the_first_start() {
    let claude_key =
        "ANTHROPIC_API_KEY is set. This key can pay for each start, also if you have a plan.\n";
    let codex_key = "OPENAI_API_KEY is set. This key can pay for each Codex start.\n";
    let unknown = |program| {
        format!(
            "The sign-in of {program} is not known. The starts can fail, or cost money on your plan or key.\n"
        )
    };
    let only_question = "They see only your question. Add --dir . to let them read this folder.\n";
    let all_files = "A Codex agent can read all your files, also your AGENTS.md. OpenAI and the other agents can get this text.\n";
    let one = |agents: &str, words: &str, lines: &str| {
        format!(
            "Checking {}.\n5 {agents} agents answer this together. They start about 30 times{words}, at most 1. Ctrl-C stops them.\n{lines}",
            agents.to_lowercase()
        )
    };
    let auth =
        |method: &str| format!("echo '{{\"loggedIn\":true,\"authMethod\":\"{method}\"}}'; exit 0");
    let codex: &[&str] = &["--codex", "default=5"];
    for (flags, call, script, key, expected) in [
        (
            &[][..],
            "claude-auth",
            auth("claude.ai"),
            Some("ANTHROPIC_API_KEY"),
            one("Claude", "", &format!("{claude_key}{only_question}")),
        ),
        (
            &[][..],
            "claude-auth",
            auth("api_key"),
            None,
            one("Claude", " on your API key", only_question),
        ),
        (
            &[][..],
            "claude-auth",
            auth("claude.ai"),
            None,
            one("Claude", " on your Claude plan", only_question),
        ),
        (
            &[][..],
            "claude-auth",
            auth("oauth_token"),
            None,
            one("Claude", " on your Claude plan or API key", only_question),
        ),
        (
            &[][..],
            "claude-auth",
            "exit 7".to_owned(),
            None,
            one(
                "Claude",
                "",
                &format!("{}{only_question}", unknown("claude")),
            ),
        ),
        (
            codex,
            "codex-login",
            "exit 0".to_owned(),
            Some("OPENAI_API_KEY"),
            one("Codex", "", &format!("{codex_key}{all_files}")),
        ),
        (
            codex,
            "codex-login",
            "exit 0".to_owned(),
            None,
            one("Codex", " on your ChatGPT plan or API key", all_files),
        ),
        (
            codex,
            "codex-login",
            "exit 7".to_owned(),
            None,
            one("Codex", "", &format!("{}{all_files}", unknown("codex"))),
        ),
    ] {
        let home = Home::new();
        ask::stand_ins(&home);
        let _server = home.stop_on_drop();
        sign(&home, call, &script);
        let mut args = vec!["ask", QUESTION, "--starts", "1"];
        args.extend(flags);
        let mut cmd = ask::terminal(&home, &args);
        if let Some(key) = key {
            cmd.env(key, KEY);
        }
        let shown = text(&output(&mut cmd).stdout).replace('\r', "");
        assert!(shown.starts_with(&expected), "{expected:?}\n{shown}");
        assert!(!shown.contains(KEY), "{shown}");
    }
}

#[test]
fn a_second_program_has_its_own_line_and_json_has_the_same_facts() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let args = [
        "ask",
        QUESTION,
        "--claude",
        "default=3",
        "--codex",
        "default=2",
        "--starts",
        "1",
    ];
    let claude =
        "ANTHROPIC_API_KEY is set. This key can pay for each start, also if you have a plan.";
    let codex = "Codex starts can count against your ChatGPT plan or your API key.";
    let shown = output(ask::terminal(&home, &args).env("ANTHROPIC_API_KEY", KEY));
    let shown = text(&shown.stdout).replace('\r', "");
    assert!(
        shown.starts_with(&format!(
            "Checking claude.\nChecking codex.\n\
3 Claude and 2 Codex agents answer this together. They start about 30 times, at most 1. Ctrl-C stops them.\n\
{claude}\n{codex}\n\
A Codex agent can read all your files, also your AGENTS.md. OpenAI and the other agents can get this text.\n"
        )),
        "{shown}"
    );
    let mut with_json = args.to_vec();
    with_json.push("--json");
    let out = output(ask::terminal(&home, &with_json).env("ANTHROPIC_API_KEY", KEY));
    let shown = text(&out.stdout).replace('\r', "");
    let reply: Value = serde_json::from_str(&shown).unwrap_or_else(|_| panic!("{shown}"));
    assert_eq!(
        reply["data"]["pays"],
        serde_json::json!({"claude": claude, "codex": codex}),
        "{shown}"
    );
    assert_eq!(reply["data"]["starts"], 1);
    assert_eq!(reply["data"]["cap"], 1);
    assert!(!shown.contains(KEY), "{shown}");
}

#[test]
fn a_refusal_repeats_no_argument_and_no_input() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    sign(&home, "claude-auth", SIGNED_OUT);
    sign(&home, "codex-login", "exit 1");
    let input = home.dir().join("question");
    fs::write(&input, "Which drawer holds the invented word?\n").unwrap();
    let lead = "t1234-lead-abcdefgh";
    let option = format!("Use {KEY}");
    let base = ["ask", "-", "--option", &option];
    for flags in [
        &[][..],
        &["--json"][..],
        &["--lead", lead][..],
        &["--lead", lead, "--json"][..],
    ] {
        let mut args = base.to_vec();
        args.extend(flags);
        let out = output(ask::terminal(&home, &args).env("HALL_TEST_INPUT", &input));
        let shown = text(&out.stdout);
        assert_eq!(out.status.code(), Some(2), "{shown}");
        for private in [KEY, lead, "invented word"] {
            assert!(!shown.contains(private), "{shown}");
        }
    }
    assert!(!home.path.exists());
}

/// A Codex that answers the card of the check in the wrong way.
const BAD_CHECK: &str = r#"#!/bin/sh
case "$*" in
  "login status") exit 0 ;;
  --version) echo 'codex-cli 0.999.0'; exit 0 ;;
esac
/bin/cat >/dev/null
printf '{"type":"item.completed","item":{"type":"agent_message","text":"web: done\\napp: none\\nagent: none\\nnetwork: none"}}\n'
printf '{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}}\n'
"#;

const TOOK_CODEX: &str = "The hall took Codex, because Claude Code is not ready. To use Claude Code, do this first:\n\
claude: not signed in. Run: claude auth login\n\
Then run the same command again.\n";

#[test]
fn the_log_of_a_codex_that_the_hall_took_names_the_step_for_claude_code() {
    let without = "To run without Codex, add --no-codex to the same command.";
    for (flags, took) in [(&[][..], true), (&["--codex", "default=5"][..], false)] {
        let home = Home::new();
        ask::stand_ins(&home);
        let _server = home.stop_on_drop();
        sign(&home, "claude-auth", SIGNED_OUT);
        let args = [&["ask", QUESTION, "--details", "--starts", "1"][..], flags].concat();
        let (exit, shown) = terminal(&home, &args);
        assert_eq!(exit, 1, "{shown}");
        let last = if took { TOOK_CODEX } else { without };
        let wanted = format!("\nYour private AGENTS.md reaches it.\n{last}");
        assert!(shown.contains(&wanted), "{shown}");
        assert_eq!(shown.contains("--no-codex"), !took, "{shown}");
        assert_eq!(shown.contains("The hall took Codex"), took, "{shown}");
    }
}

#[test]
fn a_codex_that_the_hall_took_offers_claude_code_when_its_check_fails() {
    let two_versions = r#"if [ -f "$HOME/seen" ]; then echo 'codex-cli 0.998.0'
else : >"$HOME/seen"; echo 'codex-cli 0.999.0'; fi; exit 0"#;
    for (case, problem) in [
        ("no version", "The check of this Codex could not run."),
        ("two versions", "So the hall can not check Codex 0.999.0."),
        ("wrong answer", "Codex 0.999.0 did not pass the check."),
    ] {
        let home = Home::new();
        ask::stand_ins(&home);
        let _server = home.stop_on_drop();
        sign(&home, "claude-auth", SIGNED_OUT);
        match case {
            "no version" => sign(
                &home,
                "codex-version",
                "echo 'No version here.' >&2; exit 1",
            ),
            "two versions" => sign(&home, "codex-version", two_versions),
            _ => {
                let codex = home.dir().join("bin/codex");
                fs::remove_file(&codex).unwrap();
                fs::write(&codex, BAD_CHECK).unwrap();
                fs::set_permissions(&codex, fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        let (exit, shown) = terminal(&home, &["ask", QUESTION]);
        assert_eq!(exit, 1, "{case}: {shown}");
        assert!(shown.contains(problem), "{case}: {shown}");
        assert!(shown.contains(TOOK_CODEX), "{case}: {shown}");
        assert!(!shown.contains("--no-codex"), "{case}: {shown}");
        if case != "no version" {
            continue;
        }
        assert!(
            shown.contains("Its program reports:\n> No version here.\n"),
            "{shown}"
        );
        // A command that names Codex keeps its own step.
        let (exit, shown) = terminal(&home, &["ask", QUESTION, "--codex", "default=5"]);
        assert_eq!(exit, 1, "{shown}");
        assert!(
            shown.contains(
                "\nRepair the program, then run the same command again. Or add --no-codex to it.\n"
            ),
            "{shown}"
        );
        fs::remove_file(home.dir().join("sign/claude-auth")).unwrap();
        let (exit, shown) = terminal(&home, &["ask", QUESTION]);
        assert_eq!(exit, 0, "{shown}");
        assert!(
            shown.starts_with("Checking claude.\n5 Claude agents go on with this question."),
            "{shown}"
        );
        assert!(shown.contains("\nThe agents started "), "{shown}");
        assert!(starts(&home) >= 5);
        assert_eq!(talk_count(&home), 1);
    }
}
