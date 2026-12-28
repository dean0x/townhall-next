//! Ask from a terminal, with invented questions and local stand-ins.

#[path = "support/ask.rs"]
mod ask;
mod support;

use std::fs;
use std::process::{Command, Output, Stdio};

use serde_json::Value;
use support::{Capture, Home, text};

fn output(cmd: &mut Command) -> Output {
    Capture::start(cmd, Stdio::piped()).wait()
}

const QUESTION: &str = "Which shelf can hold the meter?";

fn terminal(home: &Home, args: &[&str]) -> (i32, String) {
    let out = output(&mut ask::terminal(home, args));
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
            "This question is open already. The agents are done, and it waits for your decision. Nothing started.\nTo decide, run: hall result {id}. Its last lines name the command for your decision.\n"
        )
    );
    let (exit, shown) = terminal(&home, &["ask", QUESTION, "--details"]);
    assert_eq!(exit, 2, "{shown}");
    assert_eq!(
        shown,
        format!(
            "This question is open as {id}. It waits for a ruling. No agent started. Run hall result {id}.\n"
        )
    );
    assert_eq!(starts(&home), before);
    assert_eq!(talk_count(&home), 1);
}

#[test]
fn each_agent_call_refuses_before_a_home_exists() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    for flags in [
        &[][..],
        &["--claude", "default=5"][..],
        &["--codex", "default=5", "--json"][..],
    ] {
        let mut args = vec!["ask", QUESTION];
        args.extend(flags);
        let out = output(ask::terminal(&home, &args).env("AI_AGENT", ""));
        assert_eq!(out.status.code(), Some(2));
        assert!(!text(&out.stdout).contains(QUESTION));
        assert!(text(&out.stdout).contains("No talk opened."));
    }
    assert!(!home.path.exists());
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
    use rustix::process::Pid;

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
    use std::time::Duration;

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
    assert!(shown.starts_with("5 Claude agents go on with this question. They started 0 times, at most 60. Ctrl-C stops them.\n"), "{shown}");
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
fn the_person_screen_shows_one_line_for_each_step_and_totals_after_the_answer() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let (exit, shown) = terminal(&home, &["ask", QUESTION]);
    assert_eq!(exit, 0, "{shown}");
    let first = "5 Claude agents answer this together. They start about 30 times, at most 60. Ctrl-C stops them.\n\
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
}

#[test]
fn the_log_shows_the_real_cap_and_the_folder_choice() {
    let home = Home::new();
    ask::stand_ins(&home);
    let _server = home.stop_on_drop();
    let (exit, shown) = terminal(&home, &["ask", QUESTION, "--starts", "1", "--details"]);
    assert_eq!(exit, 1, "{shown}");
    let mut lines = shown.lines();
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
    assert!(
        shown.contains("\nThe agents get no folder.\nAdd --dir . to let them read this one.\n"),
        "{shown}"
    );
    assert!(shown.contains("\nStarts: 1 of 1.\n"), "{shown}");
    assert_eq!(starts(&home), 1);
}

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

#[test]
fn signals_end_the_agents_and_name_the_time_to_go_on() {
    use rustix::process::{Pid, Signal, kill_process, test_kill_process};
    use std::time::Duration;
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
        let ready = || -> Vec<Pid> {
            fs::read_dir(dir.join("stub"))
                .unwrap()
                .flatten()
                .filter(|entry| entry.path().join("ready").is_file())
                .filter_map(|entry| Pid::from_raw(entry.file_name().to_str()?.parse().ok()?))
                .collect()
        };
        assert!(support::wait_within(Duration::from_secs(10), || ready()
            .len()
            == 5));
        let agents = ready();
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
