//! A private process leaves only after its last work.
#![cfg(debug_assertions)]

#[path = "support/ask.rs"]
mod ask;
mod support;

use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::large_why::Peer;
use support::{Home, Process, text, wait_within};

const IDLE_MS: u64 = 300;
const IDLE: Duration = Duration::from_millis(IDLE_MS);
const END: Duration = Duration::from_secs(4);
const STEP: Duration = Duration::from_millis(700);

struct Gate {
    sink: UnixDatagram,
    path: PathBuf,
}

impl Gate {
    fn boot(home: &Home, hold: &str) -> (Self, Process) {
        let events = home.path.with_file_name("events.sock");
        let sink = UnixDatagram::bind(&events).unwrap_or_else(|error| panic!("{error}"));
        sink.set_read_timeout(Some(END))
            .unwrap_or_else(|error| panic!("{error}"));
        sink.set_write_timeout(Some(END))
            .unwrap_or_else(|error| panic!("{error}"));
        let process = Process(
            home.command(&["serve", "--detached"])
                .env("HALL_TEST_EVENTS", events)
                .env("HALL_TEST_HOLD", hold)
                .env("HALL_TEST_HALL_IDLE_MS", IDLE_MS.to_string())
                .spawn()
                .unwrap_or_else(|error| panic!("{error}")),
        );
        let path = home.path.join(".test-writer");
        (Self { sink, path }, process)
    }

    fn reached(&self, expected: &str) {
        self.reached_by(expected, Instant::now() + END);
    }

    fn reached_by(&self, expected: &str, end: Instant) {
        let mut event = [0; 64];
        for _ in 0..32 {
            let left = end.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "No {expected} event from the process.");
            self.sink
                .set_read_timeout(Some(left))
                .unwrap_or_else(|error| panic!("{error}"));
            let size = self
                .sink
                .recv(&mut event)
                .unwrap_or_else(|error| panic!("No {expected} event: {error}"));
            if &event[..size] == expected.as_bytes() {
                return;
            }
        }
        panic!("No {expected} event from the process.");
    }

    fn release(&self) {
        self.sink
            .send_to(b"c", &self.path)
            .unwrap_or_else(|error| panic!("{error}"));
    }
}

fn boot(home: &Home) -> Process {
    let process = Process(
        home.command(&["serve", "--detached"])
            .env("HALL_TEST_HALL_IDLE_MS", IDLE_MS.to_string())
            .spawn()
            .unwrap_or_else(|error| panic!("{error}")),
    );
    assert!(home.wait_for_answer());
    process
}

fn stays(process: &mut Process, time: Duration) {
    assert!(
        !wait_within(time, || process
            .0
            .try_wait()
            .unwrap_or_else(|error| panic!("{error}"))
            .is_some()),
        "The process ended too early."
    );
}

fn ends(process: &mut Process) {
    assert!(
        wait_within(END, || process
            .0
            .try_wait()
            .unwrap_or_else(|error| panic!("{error}"))
            .is_some()),
        "The process did not end."
    );
    assert!(process.wait().success());
}

fn open(peer: &mut Peer, ruling: bool) -> Value {
    peer.ok(json!({
        "op":"open", "id":"open", "format":"decision", "question":"Where is the key?",
        "options":["In the box.","On the hook."], "seats":3, "ruling":ruling
    }))["data"]
        .clone()
}

#[test]
fn an_empty_hall_ends_and_an_agent_starts_its_replacement() {
    let home = Home::new();
    let _replacement = home.stop_on_drop();
    let mut old = boot(&home);
    let since = Instant::now();
    ends(&mut old);
    assert!(since.elapsed() >= IDLE - Duration::from_millis(30));
    let answer = support::output(home.command(&["watch"]).env("CLAUDECODE", ""));
    assert!(answer.status.success(), "{}", text(&answer.stderr));
    assert!(text(&answer.stdout).starts_with("No open talks."));
    assert_ne!(
        home.server_pid().unwrap().as_raw_nonzero().get() as u32,
        old.0.id()
    );
}

#[test]
fn the_idle_time_starts_after_replay() {
    let home = Home::new();
    let (gate, mut process) = Gate::boot(&home, "before_replay");
    gate.reached("before_replay");
    stays(&mut process, IDLE * 2);
    let released = Instant::now();
    gate.release();
    ends(&mut process);
    assert!(
        released.elapsed() >= IDLE,
        "The replay used some of the idle time."
    );
}

#[test]
fn an_empty_hall_with_a_client_stays_open() {
    let home = Home::new();
    let mut process = boot(&home);
    let mut peer = Peer::new(&home);
    stays(&mut process, IDLE * 2);
    peer.ok(json!({"op":"watch"}));
    drop(peer);
    ends(&mut process);
}

#[test]
fn an_open_talk_with_no_client_keeps_the_process() {
    let home = Home::new();
    let mut process = boot(&home);
    let talk = open(&mut Peer::new(&home), false);
    stays(&mut process, IDLE * 2);
    let answer = Peer::new(&home).ok(json!({"op":"watch"}));
    assert!(
        answer["text"]
            .as_str()
            .unwrap()
            .contains(talk["talk"].as_str().unwrap())
    );
}

fn word(talk: &Value, seat: usize) -> &str {
    talk["seats"][seat]["word"]
        .as_str()
        .unwrap_or_else(|| panic!("No seat word."))
}

fn stop(home: &Home, talk: &Value) {
    Peer::new(home).ok(json!({"op":"stop", "talk":talk["talk"], "lead":talk["lead"], "id":"stop"}));
}

fn short_talk(home: &Home, limit: Duration) -> Value {
    let mut seed = home.serve();
    let talk = open(&mut Peer::new(home), false);
    assert_eq!(
        Peer::new(home).call("terminal", json!({"op":"serve_stop"}))["exit"],
        0
    );
    ends(&mut seed);
    shorten_first_step(home, limit);
    talk
}

/// Give the saved first step a short limit so the real writer timer can end the talk.
fn shorten_first_step(home: &Home, limit: Duration) {
    let db = rusqlite::Connection::open(home.path.join("hall.db"))
        .unwrap_or_else(|error| panic!("{error}"));
    let (id, numbers, fields, data, previous) = db.query_row(
        "SELECT x.talk, x.n,x.run,x.ord,x.step,x.lap,x.panel,x.grp,x.seat,x.rev,x.part,x.late,x.at,x.used,
         x.slot,x.act,x.kind,x.door,x.rid,x.hash,x.data,p.sum
         FROM entry x JOIN entry p ON p.talk=x.talk AND p.n=x.n-1
         JOIN talk t ON t.id=x.talk AND t.tail_n=x.n WHERE x.kind='start'",
        [],
        |row| {
            let mut numbers = [0_i64; 13];
            for (i, number) in numbers.iter_mut().enumerate() {
                *number = row.get(i + 1)?;
            }
            let mut fields = Vec::new();
            let id: String = row.get(0)?;
            for i in 14..19 {
                fields.push(row.get::<_, String>(i)?.into_bytes());
            }
            fields.push(row.get::<_, Vec<u8>>(19)?);
            Ok((id, numbers, fields, row.get::<_, Vec<u8>>(20)?, row.get::<_, [u8; 32]>(21)?))
        },
    ).unwrap_or_else(|error| panic!("{error}"));
    let mut data: Value = serde_json::from_slice(&data).unwrap_or_else(|error| panic!("{error}"));
    assert!(data["value"]["Start"]["limit"].is_object());
    data["value"]["Start"]["limit"] =
        serde_json::to_value(limit).unwrap_or_else(|error| panic!("{error}"));
    let data = serde_json::to_vec(&data).unwrap_or_else(|error| panic!("{error}"));
    let mut bytes = vec![id.as_bytes()];
    bytes.extend(fields.iter().map(Vec::as_slice));
    bytes.push(&data);
    let sum = hall_core::integrity::row_sum(&previous, &numbers, &bytes);
    assert_eq!(
        db.execute(
            "UPDATE entry SET data=?1, sum=?2 WHERE talk=?3 AND n=?4",
            rusqlite::params![data, sum, id, numbers[0]]
        )
        .unwrap_or_else(|error| panic!("{error}")),
        1
    );
    assert_eq!(
        db.execute(
            "UPDATE talk SET tail_sum=?1 WHERE id=?2",
            rusqlite::params![sum, id]
        )
        .unwrap_or_else(|error| panic!("{error}")),
        1
    );
}

#[test]
fn a_talk_that_times_out_without_a_client_lets_the_process_end() {
    let home = Home::new();
    short_talk(&home, STEP);
    let since = Instant::now();
    let mut process = boot(&home);
    ends(&mut process);
    assert!(since.elapsed() >= STEP + IDLE);
    let db = rusqlite::Connection::open(home.path.join("hall.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT ended FROM talk", [], |row| row.get::<_, i32>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM entry WHERE act='close'", [], |row| {
            row.get::<_, i32>(0)
        })
        .unwrap(),
        1
    );
}

#[test]
fn views_of_an_ended_talk_keep_their_bytes_after_the_process_ends() {
    let home = Home::new();
    let _replacement = home.stop_on_drop();
    let mut process = boot(&home);
    let mut peer = Peer::new(&home);
    let data = open(&mut peer, false);
    let talk = data["talk"].as_str().unwrap();
    stop(&home, &data);
    let calls: [&[&str]; 7] = [
        &["result", talk],
        &["result", talk, "--details"],
        &["result", talk, "--json"],
        &["why", talk],
        &["why", talk, "e1"],
        &["watch", talk],
        &["verify", talk],
    ];
    let before = calls.map(|args| home.run(args));
    drop(peer);
    ends(&mut process);
    for (args, expected) in calls.into_iter().zip(before) {
        let answer = home.run(args);
        assert_eq!(
            expected.status.code(),
            Some(0),
            "{args:?}: {}",
            text(&expected.stderr)
        );
        assert_eq!(answer.status, expected.status, "{args:?}");
        for (left, right) in [
            (&answer.stdout, &expected.stdout),
            (&answer.stderr, &expected.stderr),
        ] {
            assert_eq!(left.len(), right.len(), "{args:?}");
            assert_eq!(
                left.iter().zip(right).position(|(a, b)| a != b),
                None,
                "{args:?}"
            );
        }
    }
}

#[test]
fn seat_commands_do_not_restart_an_idle_process() {
    let home = Home::new();
    let _replacement = home.stop_on_drop();
    let mut process = boot(&home);
    let mut peer = Peer::new(&home);
    let talk = open(&mut peer, false);
    let word = word(&talk, 0);
    let card = peer.ok(json!({"op":"next", "word":word}));
    let code = card["data"]["code"].as_str().unwrap();
    stop(&home, &talk);
    drop(peer);
    ends(&mut process);

    let dir = home.dir();
    let children: Vec<_> = [
        &(["join", word])[..],
        &["next", word],
        &["read", word, "e1"],
        &["say", code, "pass"],
    ]
    .into_iter()
    .map(|args| support::Runner::new(&mut home.command(args), &dir))
    .collect();
    for child in children {
        let (exit, answer) = child.end_within(END);
        assert_eq!(exit, Some(5), "{answer}");
        assert!(answer.ends_with("Run hall serve.\n"), "{answer}");
    }
    assert!(home.server_pid().is_none());
    assert!(home.run(&["serve"]).status.success());
    let read = home.run(&["read", word, "e1"]);
    assert!(read.status.success());
    assert!(text(&read.stdout).contains("Where is the key?"));
}

#[test]
fn a_parked_wait_and_a_follow_get_the_end_of_the_talk() {
    let home = Home::new();
    let (gate, mut process) = Gate::boot(&home, "");
    assert!(home.wait_for_answer());
    let mut waiting = Peer::new(&home);
    let talk = open(&mut waiting, false);
    let word = word(&talk, 0);
    let card = waiting.ok(json!({"op":"next", "word":word}));
    waiting.ok(json!({"op":"say", "code":card["data"]["code"], "head":["pass"], "body":""}));
    waiting.send(json!({"door":"agent", "call":{"op":"next", "word":word, "wait":true}}));
    gate.reached("parked");
    let mut following = Peer::new(&home);
    following
        .send(json!({"door":"agent", "call":{"op":"watch", "talk":talk["talk"], "follow":true}}));
    assert_eq!(following.receive()["more"], true);
    gate.reached("following");

    stays(&mut process, IDLE * 2);
    stop(&home, &talk);
    assert!(
        waiting.receive()["text"]
            .as_str()
            .unwrap()
            .contains("STOPPED")
    );
    let final_view = following.receive();
    assert_eq!(final_view["exit"], 0);
    assert_ne!(final_view["more"], true);
    drop((waiting, following));
    ends(&mut process);
}

const SEAT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/seat.sh");

fn runner(home: &Home, talk: &Value, args: &[&str]) -> std::process::Command {
    let mut command = home.runner(
        talk["talk"]
            .as_str()
            .unwrap_or_else(|| panic!("No talk or lead word.")),
        talk["lead"]
            .as_str()
            .unwrap_or_else(|| panic!("No talk or lead word.")),
    );
    command.args(args).env("HALL_TEST_PAUSE_MS", "1");
    command
}

#[test]
fn a_talk_that_waits_for_a_ruling_keeps_the_process() {
    let home = Home::new();
    let mut process = boot(&home);
    home.stand_in(SEAT);
    let talk = open(&mut Peer::new(&home), true);
    let (exit, shown) = support::Runner::new(
        &mut runner(&home, &talk, &["--claude", "opus=3"]),
        &home.dir(),
    )
    .end();
    assert_eq!(exit, Some(0), "{shown}");
    assert!(shown.contains("waits for a ruling."), "{shown}");
    stays(&mut process, IDLE * 2);
    stop(&home, &talk);
    ends(&mut process);
}

#[test]
fn a_plain_run_does_not_restart_the_process_after_a_codex_check() {
    let home = Home::new();
    let _replacement = home.stop_on_drop();
    let talk = short_talk(&home, STEP);
    home.stand_in(SEAT);
    let dir = home.dir();
    std::fs::write(dir.join("stub/slow"), "0\n").unwrap();
    std::fs::write(dir.join("stub/version"), "codex-cli 0.178.0\n").unwrap();
    let mut process = boot(&home);
    let run = support::Runner::new(&mut runner(&home, &talk, &["--codex", "default=3"]), &dir);
    let ready = dir.join("stub/version-1/ready");
    assert!(wait_within(END, || ready.exists()), "{}", run.text());
    ends(&mut process);
    std::fs::write(dir.join("stub/version-go"), "").unwrap();
    let (exit, shown) = run.end_within(Duration::from_secs(12));
    assert_eq!(exit, Some(5), "{shown}");
    let id = talk["talk"].as_str().unwrap();
    let expected = format!("Talk {id}, 3 seats.
Starts: at most 36, 0 used.
s1, s2, s3: codex default
The text of this talk goes to: OpenAI.
The agents get no folder.
A Codex agent can read each file that your user can read. What it reads can go to OpenAI and to the other agents.
Your private AGENTS.md reaches it.
To run without Codex, add --no-codex to the same command.
Starts: 0 of 36.
codex default: no tokens reported.
Total: no tokens reported.
Nothing was saved. Run hall serve.
");
    assert_eq!(shown, expected);
    assert!(home.server_pid().is_none());
    let result = home.run(&["result", talk["talk"].as_str().unwrap()]);
    assert!(result.status.success(), "{}", text(&result.stderr));
}

#[test]
fn five_wrong_words_close_a_connection_on_both_sides_of_an_idle_end() {
    use std::io::BufRead;

    let home = Home::new();
    let mut old = boot(&home);
    let talk = open(&mut Peer::new(&home), false);
    let mut wrong = word(&talk, 0).to_owned();
    let last = wrong.pop().unwrap();
    wrong.push(if last == '0' { '1' } else { '0' });
    let check = || {
        let mut peer = Peer::new(&home);
        for _ in 0..5 {
            assert_eq!(
                peer.call("agent", json!({"op":"next", "word":wrong}))["exit"],
                2
            );
        }
        assert_eq!(peer.0.read_line(&mut String::new()).unwrap(), 0);
    };
    check();
    stop(&home, &talk);
    ends(&mut old);
    let _new = home.serve();
    check();
}

#[test]
fn twenty_clients_at_idle_close_get_one_new_process_and_one_save_each() {
    use rustix::process::{Pid, test_kill_process};
    use std::collections::BTreeSet;
    use support::Runner;

    let home = Home::new();
    let _replacement = home.stop_on_drop();
    let talk = short_talk(&home, STEP);
    let hold = "before_socket_close";
    let (gate, mut old) = Gate::boot(&home, hold);
    gate.reached(hold);
    ask::stand_ins(&home);
    let dir = home.dir();
    let close = Instant::now() + Duration::from_millis(2400);
    let launch = |mut command: std::process::Command| {
        let mut child = Runner::new(
            command
                .env("HALL_TEST_HOLD", hold)
                .env("HALL_TEST_EVENTS", home.path.with_file_name("events.sock")),
            &dir,
        );
        gate.reached_by("client queued", close);
        assert!(child.process.0.try_wait().unwrap().is_none());
        child
    };
    let mut clients = vec![
        launch(home.command(&["serve"])),
        launch(home.command(&[
            "order",
            "Check the hook first.",
            "--from",
            "facts",
            "--talk",
            talk["talk"].as_str().unwrap(),
            "--lead",
            talk["lead"].as_str().unwrap(),
            "--json",
        ])),
    ];
    for n in 0..17 {
        let question = format!("Which door serves room {n}?");
        clients.push(launch(
            home.command(&["open", "decision", &question, "--seats", "3", "--json"]),
        ));
    }
    clients.push(launch(ask::terminal(
        &home,
        &[
            "ask",
            "Which door serves the workshop?",
            "--starts",
            "1",
            "--json",
        ],
    )));
    let pids: Vec<_> = clients
        .iter()
        .map(|child| Pid::from_child(&child.process.0))
        .collect();
    assert_eq!(pids.len(), 20);
    assert!(old.0.try_wait().unwrap().is_none());
    let deadline = Instant::now() + Duration::from_secs(13);
    gate.release();
    ends(&mut old);

    let mut talks = BTreeSet::new();
    for (i, child) in clients.into_iter().enumerate() {
        let (exit, shown) = child.end_within(deadline.saturating_duration_since(Instant::now()));
        let is_ask = i == 19;
        assert_eq!(exit, Some(i32::from(is_ask)), "Client {i}: {shown}");
        if i == 0 {
            assert!(shown.starts_with("The hall is open: hall "), "{shown}");
        } else if i == 1 {
            let reply: Value = serde_json::from_str(&shown).unwrap();
            assert!(
                reply["text"]
                    .as_str()
                    .unwrap()
                    .contains("Step facts starts again."),
                "{shown}"
            );
        } else {
            // The pseudo terminal can echo its end-of-input marker before the JSON.
            let start = shown.find('{').unwrap();
            let reply: Value = serde_json::from_str(&shown[start..]).unwrap();
            if is_ask {
                assert_eq!(reply["data"]["starts"], 1, "{shown}");
            }
            let id = reply["data"]["talk"].as_str().unwrap();
            assert!(
                talks.insert(id.to_owned()),
                "Two open commands returned the same talk."
            );
        }
    }
    assert_eq!(
        pids.iter()
            .filter(|&&pid| test_kill_process(pid).is_ok())
            .count(),
        0
    );
    assert_eq!(talks.len(), 18);
    let log = std::fs::read_to_string(home.path.join("serve.log")).unwrap();
    assert_eq!(log, "start\nstop\nstart\nstop\nstart\n");
    let db = rusqlite::Connection::open(home.path.join("hall.db")).unwrap();
    for (act, count) in [("order", 1), ("open", 19)] {
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM entry WHERE act=?1", [act], |row| row
                .get::<_, i32>(
                0
            ))
            .unwrap(),
            count
        );
    }
    assert!(home.run(&["verify"]).status.success());
}

#[test]
fn the_cap_of_starts_survives_an_idle_end() {
    let home = Home::new();
    let _replacement = home.stop_on_drop();
    let talk = short_talk(&home, Duration::from_secs(3));
    home.stand_in(SEAT);
    let mut old = boot(&home);
    let args = ["--claude", "opus=3", "--starts", "1"];
    let run = || support::Runner::new(&mut runner(&home, &talk, &args), &home.dir()).end();
    let (exit, shown) = run();
    assert_eq!(exit, Some(1), "{shown}");
    assert!(shown.contains("Starts: at most 1, 0 used."), "{shown}");
    assert!(shown.contains("Starts: 1 of 1."), "{shown}");
    ends(&mut old);

    let id = talk["talk"].as_str().unwrap();
    let order = home.run(&[
        "order",
        "Check the hook first.",
        "--from",
        "facts",
        "--talk",
        id,
        "--lead",
        talk["lead"].as_str().unwrap(),
    ]);
    assert!(order.status.success(), "{}", text(&order.stderr));
    let (exit, shown) = run();
    assert_eq!(exit, Some(1), "{shown}");
    assert!(shown.contains("Starts: at most 1, 1 used."), "{shown}");
    assert!(shown.contains("Starts: 1 of 1."), "{shown}");
    assert!(!home.dir().join("stub/start-2.claim").exists());
}

#[test]
fn replacing_the_program_file_does_not_interrupt_an_open_talk() {
    use std::os::unix::fs::MetadataExt;
    use std::process::Command;

    let home = Home::new();
    let _replacement = home.stop_on_drop();
    home.stand_in(SEAT);
    let dir = home.dir();
    let program = dir.join("hall");
    let next = dir.join("next");
    for path in [&program, &next] {
        std::fs::copy(env!("CARGO_BIN_EXE_hall"), path).unwrap();
    }
    let original = std::fs::metadata(&program).unwrap().ino();
    let replacement = std::fs::metadata(&next).unwrap().ino();
    let installed = |args: &[&str]| {
        let mut command = Command::new(&program);
        command
            .env_clear()
            .env("HALL_HOME", &home.path)
            .env("HOME", &dir)
            .env("PATH", "/usr/bin:/bin")
            .args(args);
        command
    };
    let mut old = Process(
        installed(&["serve", "--detached"])
            .env("HALL_TEST_HALL_IDLE_MS", IDLE_MS.to_string())
            .spawn()
            .unwrap(),
    );
    assert!(home.wait_for_answer());
    let talk = open(&mut Peer::new(&home), false);
    std::fs::write(dir.join("stub/all"), "hold\n").unwrap();
    let run = support::Runner::new(&mut runner(&home, &talk, &["--claude", "opus=3"]), &dir);
    assert!(
        wait_within(END, || dir.join("stub/start-1/ready").exists()),
        "{}",
        run.text()
    );
    std::fs::rename(&next, &program).unwrap();
    let new_inode = std::fs::metadata(&program).unwrap().ino();
    assert_ne!(new_inode, original);
    assert_eq!(new_inode, replacement);
    stays(&mut old, IDLE * 2);
    std::fs::write(dir.join("stub/go"), "").unwrap();
    let (exit, shown) = run.end();
    assert_eq!(exit, Some(0), "{shown}");
    ends(&mut old);
    let result = support::output(&mut installed(&["result", talk["talk"].as_str().unwrap()]));
    assert!(result.status.success(), "{}", text(&result.stderr));
    assert!(
        shown.ends_with(text(&result.stdout)),
        "The saved result differs from the runner result."
    );
    assert_ne!(
        home.server_pid().unwrap().as_raw_nonzero().get() as u32,
        old.0.id()
    );
}

#[test]
fn ask_names_the_saved_result_if_the_process_ends_during_the_codex_check() {
    let home = Home::new();
    let _replacement = home.stop_on_drop();
    let talk = short_talk(&home, Duration::from_secs(3));
    home.stand_in(SEAT);
    ask::terminal_driver(&home);
    let dir = home.dir();
    std::fs::write(dir.join("stub/slow"), "0\n").unwrap();
    std::fs::write(dir.join("stub/version"), "codex-cli 0.178.0\n").unwrap();
    let mut process = boot(&home);
    let run = support::Runner::new(
        ask::terminal(
            &home,
            &[
                "ask",
                "Where is the key?",
                "--codex",
                "default=3",
                "--details",
                "--option",
                "In the box.",
                "--option",
                "On the hook.",
            ],
        )
        .env("HALL_TEST_AGENT_MS", "12000")
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", dir.join("bin").display()),
        ),
        &dir,
    );
    let ready = dir.join("stub/version-1/ready");
    assert!(wait_within(END, || ready.exists()), "{}", run.text());
    ends(&mut process);
    std::fs::write(dir.join("stub/version-go"), "").unwrap();
    let (exit, shown) = run.end_within(Duration::from_secs(12));
    assert_eq!(exit, Some(5), "{shown}");
    let id = talk["talk"].as_str().unwrap();
    assert!(
        shown
            .replace('\r', "")
            .ends_with(&format!("\n{}\n", process_ended(id))),
        "{shown}"
    );
    assert!(home.server_pid().is_none());
    let result = home.run(&["result", id]);
    assert!(result.status.success(), "{}", text(&result.stderr));
    assert!(text(&result.stdout).contains("TOO_FEW"));
}

#[test]
fn ask_says_how_to_go_on_if_the_process_stops_while_the_talk_is_open() {
    let home = Home::new();
    let _server = home.stop_on_drop();
    ask::stand_ins(&home);
    let dir = home.dir();
    std::fs::write(dir.join("stub/hold-score"), "").unwrap();
    let args = ["ask", "Where is the key?", "--claude", "default=5"];
    let ask_again = || {
        let mut command = ask::terminal(&home, &args);
        command.env("HALL_TEST_AGENT_MS", "12000");
        command
    };
    let run = support::Runner::new(&mut ask_again(), &dir);
    let held = || {
        std::fs::read_dir(dir.join("stub"))
            .unwrap()
            .flatten()
            .filter(|entry| entry.path().join("ready").is_file())
            .count()
    };
    assert!(
        wait_within(Duration::from_secs(10), || held() == 5),
        "{}",
        run.text()
    );
    let stop = support::output(&mut ask::terminal(&home, &["serve", "--stop"]));
    assert!(stop.status.success(), "{}", text(&stop.stdout));
    let (exit, shown) = run.end_within(Duration::from_secs(12));
    assert_eq!(exit, Some(5), "{shown}");
    let db = rusqlite::Connection::open(home.path.join("hall.db")).unwrap();
    let id: String = db
        .query_row("SELECT id FROM talk", [], |row| row.get(0))
        .unwrap();
    drop(db);
    assert!(
        shown
            .replace('\r', "")
            .contains(&format!("\n{}\n", process_ended(&id))),
        "{shown}"
    );

    let result = home.run(&["result", &id]);
    assert_eq!(
        text(&result.stderr),
        format!("No result yet. Run hall watch {id}.\n")
    );
    std::fs::write(dir.join("stub/go"), "").unwrap();
    let out = support::output(&mut ask_again());
    assert!(out.status.success(), "{}", text(&out.stdout));
    let talks: i64 = rusqlite::Connection::open(home.path.join("hall.db"))
        .unwrap()
        .query_row("SELECT count(*) FROM talk", [], |row| row.get(0))
        .unwrap();
    assert_eq!(talks, 1);
}

fn process_ended(talk: &str) -> String {
    format!(
        "The process in the background ended. Nothing saved is lost.\n\
         Run hall result {talk}. If it shows no result yet, run the same command again to go on."
    )
}

#[test]
fn a_repeat_after_the_step_limit_goes_on_only_if_enough_agents_answered() {
    for cap in [1, 2] {
        let home = Home::new();
        let _replacement = home.stop_on_drop();
        let talk = short_talk(&home, Duration::from_secs(6));
        let id = talk["talk"].as_str().unwrap();
        ask::stand_ins(&home);
        let mut process = boot(&home);
        let dir = home.dir();
        let cap = cap.to_string();
        let args = [
            "ask",
            "Where is the key?",
            "--claude",
            "default=3",
            "--option",
            "In the box.",
            "--option",
            "On the hook.",
            "--details",
            "--starts",
            &cap,
        ];
        let (exit, shown) = support::Runner::new(&mut ask::terminal(&home, &args), &dir).end();
        assert_eq!(exit, Some(1), "{shown}");
        assert!(
            shown.contains(&format!("Starts: {cap} of {cap}.")),
            "{shown}"
        );
        {
            let mut peer = Peer::new(&home);
            assert!(wait_within(Duration::from_secs(9), || {
                let due = peer.ok(json!({"op":"due", "talk":id, "json":true}));
                due["data"]["step"] != 1 || due["data"]["seats"] == json!([])
            }));
        }
        let (exit, shown) = support::Runner::new(&mut ask::terminal(&home, &args), &dir).end();
        assert_eq!(exit, Some(1), "{shown}");
        if cap == "1" {
            assert!(!shown.contains(id), "{shown}");
            assert!(shown.contains("Talk t"), "{shown}");
            let result = home.run(&["result", id]);
            assert!(text(&result.stdout).contains("TOO_FEW"));
        } else {
            assert!(
                shown.contains(&format!("This question is open as {id} ")),
                "{shown}"
            );
        }
        if process.0.try_wait().unwrap().is_none() {
            drop(Peer::new(&home).call("terminal", json!({"op":"serve_stop"})));
        }
    }
}
