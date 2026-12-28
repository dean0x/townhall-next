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
    open["data"]["talk"].as_str().unwrap().to_owned()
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
