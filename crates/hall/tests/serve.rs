//! The process serves real clients over its private socket.

mod support;

#[cfg(debug_assertions)]
use std::io::BufReader;
use std::io::{BufRead, Write};
#[cfg(debug_assertions)]
use std::os::unix::net::UnixStream;
use std::time::Duration;

use serde_json::{Value, json};
use support::large_why::{self, Peer};
use support::{Home, PROTOCOL};

fn open(peer: &mut Peer, again: bool, id: &str) -> Value {
    peer.ok(
        json!({"op":"open","id":id,"format":"decision","again":again,"question":"Where shall we put the meeting room?",
        "options":["Use the east room", "Use the west room"],"seats":3,"width":1}),
    )["data"]
        .clone()
}

#[cfg(debug_assertions)]
fn nothing_yet(word: &str) -> String {
    format!(
        "Nothing yet. The talk goes on, and your seat is not finished.\nRun this again: hall next {word} --wait\nIt waits up to 100 seconds by itself. Repeat it until you get a card or the result. Do not write a loop."
    )
}

fn seat(data: &Value, n: usize) -> &str {
    data["seats"][n]["word"]
        .as_str()
        .unwrap_or_else(|| panic!("missing text"))
}

#[test]
fn rejects_a_wrong_protocol_without_stopping_the_process() {
    let home = Home::new();
    let _process = home.serve();
    let talk = open(&mut Peer::new(&home), false, "open-one")["talk"].clone();
    for protocol in [2, 4] {
        let mut old = Peer::raw(&home);
        assert_eq!(old.receive()["protocol"], PROTOCOL);
        // Send only the hello. The process closes this socket after the refusal.
        old.send(json!({"protocol":protocol}));
        let answer = old.receive();
        assert_eq!(answer["exit"], 5);
        assert_eq!(
            answer["text"],
            "Another version of hall still runs in the background. It ends one minute after its last work.\n\
             An open question is work too. Wait, then run the same command again.\n\
             Or run hall serve --stop in your own terminal. It saves each open question, and you can go on with it later."
        );
    }
    let mut peer = Peer::new(&home);
    let open_talks = peer.ok(json!({"op":"watch"}))["text"].clone();
    assert_eq!(
        open_talks.as_str().map(|text| text.lines().count()),
        Some(2)
    );
    let checked = peer.ok(json!({"op":"verify","talk":talk}));
    assert_eq!(
        checked["text"],
        "Checked 1 talks. No damage found. Run hall watch."
    );
}

#[test]
fn a_repeated_open_gives_the_same_talk_with_its_groups() {
    let home = Home::new();
    let _process = home.serve();
    let mut peer = Peer::new(&home);
    let call = |id: &str, groups: u16| json!({"op":"open","id":id,"format":"decision","question":"Where shall we meet?","seats":6,"width":1,"groups":groups});
    let mut first = peer.ok(call("open-one", 2));
    let line = "The seats are in 2 blind groups. The hall keeps discussions in their groups until the last vote ends.\n\
                A seat word lets you read that seat's card, with its group's discussion. To stay blind, do not use the seat words yourself.\n";
    assert_eq!(first["text"].as_str().unwrap().matches(line).count(), 1);
    // A client that lost the answer sends the same request on another connection.
    let mut again = Peer::new(&home).ok(call("open-one", 2));
    assert_eq!(
        first["data"].as_object_mut().unwrap().remove("new"),
        Some(json!(true))
    );
    assert_eq!(
        again["data"].as_object_mut().unwrap().remove("new"),
        Some(json!(false))
    );
    assert!(first == again, "Other fields of the repeat differ.");
    // Wrong numbers save nothing, and the process is the one that says so.
    for (n, groups) in (0..).zip([0, 4]) {
        let mut call = call(&format!("open-wrong-{n}"), groups);
        call["again"] = json!(true);
        let answer = peer.call("agent", call);
        assert_eq!(answer["exit"], 2);
        assert_eq!(
            answer["text"],
            "A talk has 1 to 3 groups, with at least 3 seats in each. Run hall open again with other numbers after --seats and --groups.\n"
        );
    }
    let open_talks = peer.ok(json!({"op":"watch"}))["text"].clone();
    assert_eq!(
        open_talks.as_str().map(|text| text.lines().count()),
        Some(2)
    );
}

#[test]
fn open_gives_the_start_count_and_names_an_existing_talk() {
    let home = Home::new();
    let process = home.serve();
    let mut peer = Peer::new(&home);
    let first = open(&mut peer, false, "first-open");
    assert_eq!(first["starts"], 18);
    assert_eq!(first["new"], true);
    let talk = first["talk"].as_str().unwrap();
    let duplicate = peer.call("agent", json!({"op":"open","id":"other-open","format":"decision","question":"Where shall we put the meeting room?","seats":3}));
    assert_eq!(duplicate["exit"], 3);
    assert_eq!(duplicate["data"]["talk"], talk);
    assert_eq!(
        duplicate["text"],
        format!("This question is already open as {talk}. Run hall watch {talk} or use --again.")
    );
    drop(process);
}

#[test]
fn only_the_terminal_can_repeat_its_open() {
    let home = Home::new();
    let process = home.serve();
    let mut peer = Peer::new(&home);
    let call = json!({"op":"open","id":"terminal-open","format":"decision","question":"Where shall we meet?","seats":3});
    let first = peer.call("terminal", call.clone());
    assert_eq!(first["exit"], 0);
    let talk = first["data"]["talk"].as_str().unwrap();
    for source in ["agent", "relay"] {
        let response = Peer::new(&home).call(source, call.clone());
        assert_eq!(response["exit"], 5);
        assert!(response.get("data").is_none());
        assert_eq!(
            response["text"],
            format!("Use a terminal or give the lead word for this talk. Talk: {talk}.")
        );
    }
    let repeated = peer.call("terminal", call);
    assert_eq!(repeated["data"]["new"], false);
    assert_eq!(repeated["data"]["talk"], talk);
    drop(process);
}

#[test]
fn run_gives_the_original_inputs_only_to_an_authorized_caller() {
    let home = Home::new();
    let process = home.serve();
    let mut peer = Peer::new(&home);
    let data = open(&mut peer, false, "some-open");
    let talk = &data["talk"];
    let call = json!({"op":"run","talk":talk});
    let refused = peer.call("agent", call.clone());
    assert_eq!(refused["exit"], 5);
    assert!(refused.get("data").is_none());
    let expected = json!({"seats":3,"width":1,"format":"decision","question":"Where shall we put the meeting room?","options":["Use the east room", "Use the west room"],"starts":18});
    let terminal = peer.call("terminal", call.clone());
    assert_eq!(terminal["data"], expected);
    let authorized = peer.ok(json!({"op":"run","talk":talk,"lead":data["lead"]}));
    assert_eq!(authorized["data"], expected);
    drop(process);
}

#[test]
fn due_json_names_the_limit_and_the_step() {
    let home = Home::new();
    let process = home.serve();
    let mut peer = Peer::new(&home);
    let data = open(&mut peer, false, "one-open");
    let talk = &data["talk"];
    let call = json!({"op":"due","talk":talk,"json":true});
    let due = peer.ok(call.clone());
    assert_eq!(due["data"]["asked"], 3);
    assert_eq!(due["data"]["kind"], "collect");
    assert_eq!(due["data"]["ends"], "step");
    let left = due["data"]["left"].as_u64().unwrap();
    assert!((890..=900).contains(&left));
    let stopped = peer.call("terminal", json!({"op":"stop","id":"one-stop","talk":talk}));
    assert_eq!(stopped["exit"], 0);
    let ended = peer.ok(call);
    let fields = ended["data"].as_object().unwrap();
    assert!(!fields.contains_key("left") && !fields.contains_key("ends"));
    drop(process);
}

#[test]
fn the_process_sets_the_width_of_an_open_that_names_none() {
    let home = Home::new();
    let _process = home.serve();
    let mut peer = Peer::new(&home);
    for (seats, width, expected) in [
        (3, None, 5),
        (50, None, 5),
        (51, None, 16),
        (500, None, 16),
        (3, Some(50), 50),
        (500, Some(1), 1),
    ] {
        let mut call = json!({"op":"open","id":format!("open-{seats}-{expected}"),"format":"decision","question":"Where shall we meet?","seats":seats,"again":true});
        if let Some(width) = width {
            call["width"] = json!(width);
        }
        let opened = peer.ok(call.clone());
        let run = peer
            .ok(json!({"op":"run","talk":opened["data"]["talk"],"lead":opened["data"]["lead"]}));
        assert_eq!(run["data"]["seats"], seats);
        assert_eq!(run["data"]["width"], expected);
        // The same request after a lost answer opens no second talk.
        let repeated = peer.ok(call);
        assert_eq!(repeated["data"]["new"], false);
        assert_eq!(repeated["data"]["talk"], opened["data"]["talk"]);
    }
    for width in [0, 51] {
        let answer = peer.call(
            "agent",
            json!({"op":"open","id":format!("wrong-{width}"),"format":"decision","question":"Where shall we meet?","seats":500,"width":width,"again":true}),
        );
        assert_eq!(answer["exit"], 2);
        assert_eq!(
            answer["text"],
            "The width is a number from 1 to 50. Run hall open again with such a number after --width.\n"
        );
    }
}

#[test]
fn the_process_takes_only_the_name_of_a_format() {
    let home = Home::new();
    let _process = home.serve();
    let mut peer = Peer::new(&home);
    let base =
        json!({"op":"open","id":"open-one","question":"Where shall we meet?","seats":3,"width":1});
    let mut call = |format: Option<Value>| {
        let mut call = base.clone();
        if let Some(format) = format {
            call["format"] = format;
        }
        let answer = peer.call("agent", call);
        assert_eq!(answer["exit"], 2, "{answer}");
        answer["text"].clone()
    };
    for name in [
        "",
        "Decision",
        "vote",
        "decision.toml",
        "../formats/decision.toml",
    ] {
        assert_eq!(
            call(Some(json!(name))),
            "Unknown format. Run hall open again with one of these names: decision, review, devil, forecast, cause, debate, retro."
        );
    }
    for wrong in [None, Some(json!({"steps":[]})), Some(Value::Null)] {
        assert_eq!(call(wrong), "Invalid request line. Run hall watch.");
    }
    let nothing = peer.ok(json!({"op":"watch"}));
    assert!(
        nothing["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("No open talks."))
    );
}

#[test]
fn a_silent_client_and_invalid_lines_do_not_hold_other_clients() {
    let home = Home::new();
    let _process = home.serve();
    let _silent = Peer::raw(&home);
    let mut large = Peer::new(&home);
    large
        .0
        .get_mut()
        .write_all(&vec![b' '; 1_048_577])
        .unwrap_or_else(|error| panic!("{error:?}"));
    assert_eq!(large.receive()["exit"], 2);
    let mut peer = Peer::new(&home);
    writeln!(peer.0.get_mut(), "not json").unwrap_or_else(|error| panic!("{error:?}"));
    assert_eq!(peer.receive()["exit"], 2);
    assert_eq!(
        peer.call("agent", json!({"op":"serve","extra":0}))["exit"],
        2
    );
    peer.ok(json!({"op":"serve"}));
}

#[test]
fn serves_a_talk_and_replays_it_after_restart() {
    let home = Home::new();
    let mut process = home.serve();
    let mut peer = Peer::new(&home);
    let data = open(&mut peer, false, "open-one");
    let talk = &data["talk"];
    let word = seat(&data, 0);
    peer.ok(json!({"op":"join","word":word,"family":"red"}));
    let card = peer.ok(json!({"op":"next","word":word}));
    let code = &card["data"]["code"];
    let say = json!({"op":"say","code":code,"head":["pass"],"body":""});
    let receipt = peer.ok(say.clone());
    process.kill();
    let mut process = home.serve();
    let mut peer = Peer::new(&home);
    assert_eq!(peer.ok(say.clone()), receipt);
    assert_eq!(
        peer.call(
            "terminal",
            json!({"op":"order","id":"order-one","talk":talk,"text":"Use a quiet room."})
        )["exit"],
        0
    );
    assert_eq!(
        peer.call("terminal", json!({"op":"stop","id":"stop-one","talk":talk}))["exit"],
        0
    );
    let result = peer.ok(json!({"op":"result","talk":talk,"json":true}));
    assert!(
        result["text"]
            .as_str()
            .unwrap_or_else(|| panic!("missing text"))
            .contains("STOPPED")
    );
    peer.ok(json!({"op":"why","talk":talk}));
    peer.ok(json!({"op":"verify","talk":talk}));
    assert_eq!(peer.call("terminal", json!({"op":"serve_stop"}))["exit"], 0);
    assert!(process.wait().success());
}

#[test]
fn counts_wrong_words_and_engine_code_refusals_on_one_connection() {
    let home = Home::new();
    let _process = home.serve();
    let mut peer = Peer::new(&home);
    let data = open(&mut peer, false, "open-one");
    let mut wrong = seat(&data, 0).to_owned();
    let last = wrong.pop().unwrap_or_else(|| panic!("missing word"));
    wrong.push(if last == '0' { '1' } else { '0' });
    let bad = json!({"op":"next","word":wrong});
    let mut answer = Value::Null;
    for _ in 0..4 {
        answer = peer.call("agent", bad.clone());
        assert_eq!(answer["exit"], 2);
    }
    let unknown = peer.call("agent", json!({"op":"next","word":"unknown"}));
    assert_eq!(unknown, answer);
    assert_eq!(
        peer.0
            .read_line(&mut String::new())
            .unwrap_or_else(|error| panic!("{error:?}")),
        0
    );

    let mut peer = Peer::new(&home);
    let bad = json!({"op":"say","code":format!("{}-s1-1.1-o0.0-00000000", data["talk"].as_str().unwrap_or_else(|| panic!("missing text"))),"head":["pass"],"body":""});
    for _ in 0..5 {
        assert_eq!(peer.call("agent", bad.clone())["exit"], 2);
    }
    assert_eq!(
        peer.0
            .read_line(&mut String::new())
            .unwrap_or_else(|error| panic!("{error:?}")),
        0
    );
}

#[test]
fn only_the_right_door_or_the_lead_of_this_talk_can_control_it() {
    let home = Home::new();
    let _process = home.serve();
    let mut peer = Peer::new(&home);
    let data = open(&mut peer, false, "open-one");
    let other = open(&mut peer, true, "open-two");
    let talk = &data["talk"];
    let lead = &data["lead"];
    peer.send(json!({"call":{"op":"serve"}}));
    assert_eq!(peer.receive()["exit"], 2);
    for call in [
        json!({"op":"order","id":"order-one","talk":talk,"text":"Use a quiet room."}),
        json!({"op":"rule","id":"rule-one","talk":talk,"run":0,"choice":"A","reason":"It fits."}),
        json!({"op":"stop","id":"stop-one","talk":talk}),
        json!({"op":"run","talk":talk}),
        json!({"op":"serve_stop"}),
        json!({"op":"due","talk":talk,"words":true}),
    ] {
        assert_eq!(peer.call("agent", call)["exit"], 5);
    }
    assert_eq!(
        peer.call("terminal", json!({"op":"due","talk":talk,"words":true}))["exit"],
        5
    );
    let wrong = peer.call(
        "agent",
        json!({"op":"stop","id":"stop-one","talk":talk,"lead":other["lead"]}),
    );
    assert_eq!(wrong["exit"], 2);
    let due = peer.ok(json!({"op":"due","talk":talk,"words":true,"lead":lead}));
    assert!(
        due["text"]
            .as_str()
            .unwrap_or_else(|| panic!("missing text"))
            .contains(seat(&data, 0))
    );
    assert!(
        !peer
            .ok(json!({"op":"due","talk":talk,"json":true}))
            .to_string()
            .contains(seat(&data, 0))
    );
    peer.ok(json!({"op":"stop","id":"stop-one","talk":talk,"lead":lead}));
}

#[cfg(debug_assertions)]
mod waits {
    use super::*;
    use rustix::process::{Resource, getrlimit, setrlimit, test_kill_process};
    use std::cell::RefCell;
    use std::io::{ErrorKind, Read};
    use std::os::unix::net::UnixDatagram;
    use std::path::PathBuf;
    use support::{Process, wait_until};

    struct Probe {
        sink: UnixDatagram,
        gate: PathBuf,
        buffered: RefCell<Vec<Vec<u8>>>,
    }

    impl Probe {
        fn start(home: &Home, hold: &str) -> (Self, Process) {
            let started = Self::boot(home, hold);
            assert!(home.wait_for_answer());
            started
        }

        fn boot(home: &Home, hold: &str) -> (Self, Process) {
            let name = home.path.with_file_name("events.sock");
            let sink = UnixDatagram::bind(&name).unwrap_or_else(|error| panic!("{error}"));
            sink.set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap_or_else(|error| panic!("{error}"));
            let process = Process(
                home.command(&["serve", "--detached"])
                    .env("HALL_TEST_EVENTS", &name)
                    .env("HALL_TEST_HOLD", hold)
                    .spawn()
                    .unwrap_or_else(|error| panic!("{error}")),
            );
            (
                Self {
                    sink,
                    gate: home.path.join(".test-writer"),
                    buffered: RefCell::default(),
                },
                process,
            )
        }

        fn event(&self, name: &str) {
            self.event_where(name, |event| event == name.as_bytes());
        }

        fn event_where(&self, name: &str, matches: impl Fn(&[u8]) -> bool) -> Vec<u8> {
            let mut buffered = self.buffered.borrow_mut();
            if let Some(i) = buffered.iter().position(|event| matches(event)) {
                return buffered.remove(i);
            }
            let mut bytes = [0; 64];
            for _ in 0..128 {
                let size = self
                    .sink
                    .recv(&mut bytes)
                    .unwrap_or_else(|error| panic!("No {name}: {error}"));
                if matches(&bytes[..size]) {
                    return bytes[..size].to_vec();
                }
                buffered.push(bytes[..size].to_vec());
            }
            panic!("No {name}")
        }

        fn release(&self, command: u8) {
            self.sink
                .send_to(&[command], &self.gate)
                .unwrap_or_else(|error| panic!("{error}"));
        }
    }

    fn restart(home: &Home, hold: &str) -> (Probe, Process) {
        for path in [
            home.path.join(".test-writer"),
            home.path.with_file_name("events.sock"),
        ] {
            match std::fs::remove_file(path) {
                Ok(()) => (),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                Err(error) => panic!("{error}"),
            }
        }
        Probe::start(home, hold)
    }

    mod kills {
        //! These tests kill the process. They do not test a loss of power.
        use super::*;
        use rusqlite::Connection;
        use serde::{Deserialize, Serialize};
        use std::collections::{BTreeMap, BTreeSet};
        use std::fs::{self, File};
        use std::path::Path;
        use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
        use std::thread::{self, JoinHandle};
        use std::time::Instant;

        #[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
        enum Key {
            Code(String),
            Call(String),
        }

        #[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
        struct Send {
            key: Key,
            bytes: Vec<u8>,
        }

        #[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
        pub(super) struct Answer {
            exit: i64,
            text: String,
            pub(super) entry: Option<i64>,
            talk: Option<String>,
        }

        impl Answer {
            pub(super) fn from_wire(value: &Value) -> Self {
                let text = string(&value["text"]);
                let entry = value["data"]["entry"]
                    .as_u64()
                    .and_then(|n| i64::try_from(n).ok())
                    .or_else(|| value["data"]["entry"].as_str().and_then(entry_number))
                    .or_else(|| {
                        text.lines()
                            .take(2)
                            .flat_map(str::split_ascii_whitespace)
                            .find_map(entry_number)
                    });
                Self {
                    exit: value["exit"]
                        .as_i64()
                        .unwrap_or_else(|| panic!("No exit: {value}")),
                    text: text.into(),
                    entry,
                    talk: value["data"]["talk"].as_str().map(String::from),
                }
            }
        }

        pub(super) fn string(value: &Value) -> &str {
            value.as_str().unwrap_or_else(|| panic!("Expected text."))
        }

        fn entry_number(text: &str) -> Option<i64> {
            text.trim_end_matches(['.', ':'])
                .strip_prefix('e')?
                .parse()
                .ok()
        }

        #[derive(Debug, Deserialize, Serialize)]
        enum Event {
            Send { wave: u32, request: Send },
            Answer(Answer),
        }

        #[derive(Debug)]
        struct Attempt {
            wave: u32,
            request: Send,
            answer: Option<Answer>,
        }

        fn record(file: &mut File, event: &Event) {
            serde_json::to_writer(&mut *file, event).unwrap_or_else(|error| panic!("{error}"));
            writeln!(file).unwrap_or_else(|error| panic!("{error}"));
            file.flush().unwrap_or_else(|error| panic!("{error}"));
        }

        fn journal(path: &Path) -> Vec<Attempt> {
            let file = File::open(path).unwrap_or_else(|error| panic!("{error}"));
            let mut attempts: Vec<Attempt> = Vec::new();
            for (i, line) in std::io::BufReader::new(file)
                .lines()
                .take(200_001)
                .enumerate()
            {
                assert!(i < 200_000, "The client file has too many lines");
                let line = line.unwrap_or_else(|error| panic!("{error}"));
                match serde_json::from_str(&line).unwrap_or_else(|error| panic!("{error}")) {
                    Event::Send { wave, request } => attempts.push(Attempt {
                        wave,
                        request,
                        answer: None,
                    }),
                    Event::Answer(answer) => {
                        let last = attempts
                            .last_mut()
                            .unwrap_or_else(|| panic!("Answer without a send"));
                        assert!(
                            last.answer.replace(answer).is_none(),
                            "Two answers for one send"
                        );
                    }
                }
            }
            attempts
        }

        pub(super) fn copy_log(home: &Home) -> (Connection, tempfile::TempDir) {
            let scratch = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
            fs::copy(home.path.join("hall.db"), scratch.path().join("hall.db"))
                .unwrap_or_else(|error| panic!("Copy store: {error}"));
            let wal = home.path.join("hall.db-wal");
            match fs::copy(&wal, scratch.path().join("hall.db-wal")) {
                Ok(_) => (),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound && !wal.exists() => (),
                Err(error) => panic!("Copy WAL: {error}"),
            }
            (
                Connection::open(scratch.path().join("hall.db"))
                    .unwrap_or_else(|error| panic!("{error}")),
                scratch,
            )
        }

        fn send(call: Value) -> Send {
            let key = if call["op"] == "say" {
                Key::Code(string(&call["code"]).into())
            } else {
                Key::Call(string(&call["id"]).into())
            };
            let bytes = format!("{}\n", json!({"door":"agent", "call":call})).into_bytes();
            Send { key, bytes }
        }

        fn transmit(peer: &mut Peer, client: &mut File, wave: u32, request: &Send) {
            record(
                client,
                &Event::Send {
                    wave,
                    request: request.clone(),
                },
            );
            peer.0
                .get_mut()
                .write_all(&request.bytes)
                .unwrap_or_else(|error| panic!("{error}"));
        }

        #[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
        enum Identity {
            Call(String),
            Say {
                talk: String,
                seat: i64,
                step: i64,
                lap: i64,
                ord: i64,
                rev: i64,
            },
        }

        impl Identity {
            fn from_send(send: &Send) -> Option<Self> {
                match &send.key {
                    Key::Call(id) => Some(Self::Call(id.clone())),
                    Key::Code(code) => {
                        let mut fields = code.split('-');
                        let talk = fields.next()?.to_owned();
                        let seat = fields.next()?.strip_prefix('s')?.parse().ok()?;
                        let (step, lap) = fields.next()?.split_once('.')?;
                        let (ord, rev) = fields.next()?.strip_prefix('o')?.split_once('.')?;
                        Some(Self::Say {
                            talk,
                            seat,
                            step: step.parse().ok()?,
                            lap: lap.parse().ok()?,
                            ord: ord.parse().ok()?,
                            rev: rev.parse().ok()?,
                        })
                    }
                }
            }
        }

        #[derive(Debug)]
        struct Saved {
            talk: String,
            n: i64,
            part: i64,
            act: String,
            kind: String,
            body: Option<String>,
            data: Value,
        }

        fn rows(db: &Connection) -> Result<BTreeMap<Identity, Vec<Saved>>, String> {
            let mut stmt = db.prepare(
                "SELECT e.talk, e.n, e.act, e.kind, b.text, e.rid, e.seat, e.step, e.lap,
                        e.ord, e.rev, e.part, e.data
                 FROM entry e LEFT JOIN body b USING (talk, n)
                 WHERE e.act IN ('say', 'open', 'order', 'rule', 'stop') ORDER BY e.talk, e.n LIMIT 100001",
            ).map_err(|error| error.to_string())?;
            let mut groups: BTreeMap<Identity, Vec<Saved>> = BTreeMap::new();
            let mut rows = stmt.query([]).map_err(|error| error.to_string())?;
            for i in 0..=100_000 {
                let Some(row) = rows.next().map_err(|error| error.to_string())? else {
                    return Ok(groups);
                };
                if i == 100_000 {
                    break;
                }
                let (identity, saved) = read_row(row).map_err(|error| error.to_string())?;
                groups.entry(identity).or_default().push(saved);
            }
            Err("Too many rows in the log copy".into())
        }

        fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(Identity, Saved)> {
            let talk: String = row.get(0)?;
            let act: String = row.get(2)?;
            let identity = if act == "say" {
                Identity::Say {
                    talk: talk.clone(),
                    seat: row.get(6)?,
                    step: row.get(7)?,
                    lap: row.get(8)?,
                    ord: row.get(9)?,
                    rev: row.get(10)?,
                }
            } else {
                Identity::Call(row.get(5)?)
            };
            let bytes: Vec<u8> = row.get(12)?;
            let data = serde_json::from_slice(&bytes).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    12,
                    rusqlite::types::Type::Blob,
                    Box::new(error),
                )
            })?;
            Ok((
                identity,
                Saved {
                    talk,
                    n: row.get(1)?,
                    part: row.get(11)?,
                    act,
                    kind: row.get(3)?,
                    body: row.get(4)?,
                    data,
                },
            ))
        }

        fn compare(
            db: &Connection,
            attempts: &[Attempt],
            cut: Option<u32>,
        ) -> Result<bool, String> {
            let saved = rows(db)?;
            let mut seen = BTreeMap::new();
            let mut claimed = BTreeSet::new();
            let mut answered = BTreeSet::new();
            let mut pending = BTreeSet::new();
            let mut hit = false;
            for attempt in attempts {
                let identity = Identity::from_send(&attempt.request)
                    .ok_or("Invalid act code in client file")?;
                if let Some(old) = seen.insert(identity.clone(), &attempt.request)
                    && old != &attempt.request
                {
                    return Err(format!("A repeat changed its request: {identity:?}"));
                }
                let parts = saved.get(&identity).map_or(&[][..], Vec::as_slice);
                if let Some(answer) = &attempt.answer {
                    answered.insert(identity.clone());
                    if answer.exit == 0 {
                        let first = parts
                            .first()
                            .ok_or_else(|| format!("Receipt without a row: {answer:?}"))?;
                        if answer.entry != Some(first.n)
                            || answer.talk.as_ref().is_some_and(|talk| *talk != first.talk)
                        {
                            return Err(format!(
                                "Wrong receipt: {answer:?}, expected {} e{}",
                                first.talk, first.n
                            ));
                        }
                    } else if !parts.is_empty() {
                        return Err(format!("Refused request has rows: {identity:?}"));
                    }
                } else {
                    pending.insert(identity.clone());
                    hit |= cut == Some(attempt.wave) && !parts.is_empty();
                }
                if !parts.is_empty() && claimed.insert(identity) {
                    check_parts(&attempt.request, parts)?;
                }
            }
            if cut.is_none() {
                if let Some(extra) = saved.keys().find(|key| !claimed.contains(*key)) {
                    return Err(format!("Row without a send: {extra:?}"));
                }
                if let Some(key) = pending.difference(&answered).next() {
                    return Err(format!("Send without an answer: {key:?}"));
                }
                check_steps(db)?;
            }
            Ok(hit)
        }

        fn check_parts(send: &Send, parts: &[Saved]) -> Result<(), String> {
            let request: Value =
                serde_json::from_slice(&send.bytes).map_err(|error| error.to_string())?;
            let call = &request["call"];
            let first = &parts[0];
            let op = string(&call["op"]);
            let body = match op {
                "open" => call["question"].as_str(),
                "order" => call["text"].as_str(),
                "rule" | "stop" => call["reason"].as_str(),
                "say" => call["body"].as_str(),
                _ => return Err(format!("Unexpected input: {op}")),
            }
            .filter(|body| !body.is_empty());
            if !call["talk"].is_null() && call["talk"] != first.talk {
                return Err(format!("Wrong talk: {first:?}"));
            }
            let bodies: Vec<_> = body.map_or_else(
                || vec![None],
                |body| {
                    if op == "say" {
                        body.split("\n---\n").map(Some).collect()
                    } else {
                        vec![Some(body)]
                    }
                },
            );
            if bodies.len() != parts.len() {
                return Err(format!(
                    "Wrong part count: expected {}, got {parts:?}",
                    bodies.len()
                ));
            }
            for (i, (body, row)) in bodies.iter().zip(parts).enumerate() {
                if row.act != op
                    || row.body.as_deref() != *body
                    || row.talk != first.talk
                    || row.n != first.n + i as i64
                    || (op == "say" && (row.part != i as i64 || call["head"][0] != row.kind))
                {
                    return Err(format!("Wrong content or part: {row:?}"));
                }
            }
            if op == "rule" && first.data["value"]["Rule"]["choice"] != call["choice"] {
                return Err(format!("Wrong ruling: {first:?}"));
            }
            if op == "say" && first.kind == "score" {
                let args = call["head"].as_array().ok_or("Missing score arguments")?;
                let scores: BTreeMap<_, _> = args
                    .iter()
                    .skip(1)
                    .map_while(|arg| string(arg).split_once('='))
                    .map(|(option, score)| (option, score.parse::<i64>()))
                    .map(|(option, score)| score.map(|score| (option, score)))
                    .collect::<Result<_, _>>()
                    .map_err(|error| error.to_string())?;
                if first.data["value"]["Say"]["Score"]["scores"] != json!(scores) {
                    return Err(format!("Wrong score: {first:?}"));
                }
            }
            Ok(())
        }

        fn check_steps(db: &Connection) -> Result<(), String> {
            for (failure, sql) in [
                (
                    "Duplicate close",
                    "SELECT COUNT(*) FROM (
                    SELECT 1 FROM entry NOT INDEXED WHERE act = 'close'
                    GROUP BY talk, run, step, lap, panel, grp HAVING COUNT(*) <> 1)",
                ),
                (
                    "Start without the previous close",
                    "SELECT COUNT(*) FROM entry AS start
                    WHERE start.act = 'record' AND start.kind = 'start' AND EXISTS (
                        SELECT 1 FROM entry AS prev
                        WHERE prev.talk = start.talk AND prev.run = start.run
                        AND prev.panel = start.panel AND prev.grp = start.grp AND prev.n < start.n
                        AND prev.act = 'record' AND prev.kind = 'start'
                        AND prev.n = (SELECT MAX(p.n) FROM entry AS p WHERE p.talk = start.talk
                            AND p.run = start.run AND p.panel = start.panel AND p.grp = start.grp
                            AND p.act = 'record' AND p.kind = 'start' AND p.n < start.n)
                        AND NOT EXISTS (SELECT 1 FROM entry AS c WHERE c.talk = prev.talk
                            AND c.run = prev.run AND c.step = prev.step AND c.lap = prev.lap
                            AND c.panel = prev.panel AND c.grp = prev.grp AND c.act = 'close'
                            AND c.n > prev.n AND c.n < start.n))",
                ),
                (
                    "Order without its restart",
                    "SELECT COUNT(*) FROM entry AS o WHERE o.act = 'order'
                    AND json_extract(CAST(o.data AS TEXT), '$.value.Order.restart') IS NOT NULL
                    AND NOT EXISTS (SELECT 1 FROM entry AS s WHERE s.talk = o.talk AND s.n = o.n + 1
                        AND s.run = o.ord AND s.ord = o.ord AND s.lap = 1 AND s.kind = 'start'
                        AND s.panel = o.panel AND s.grp = o.grp
                        AND s.step = json_extract(CAST(o.data AS TEXT), '$.value.Order.restart'))",
                ),
                (
                    "Restart without its order",
                    "SELECT COUNT(*) FROM entry AS s
                    WHERE s.kind = 'start' AND s.run <> 0
                    AND NOT EXISTS (SELECT 1 FROM entry AS earlier WHERE earlier.talk = s.talk
                        AND earlier.run = s.run AND earlier.kind = 'start' AND earlier.n < s.n)
                    AND NOT EXISTS (SELECT 1 FROM entry AS o WHERE o.talk = s.talk
                        AND o.n = s.n - 1 AND o.act = 'order' AND o.ord = s.run
                        AND json_extract(CAST(o.data AS TEXT), '$.value.Order.restart') = s.step)",
                ),
            ] {
                let count: i64 = db
                    .query_row(sql, [], |row| row.get(0))
                    .map_err(|error| error.to_string())?;
                if count != 0 {
                    return Err(format!("{failure}: {count}"));
                }
            }
            Ok(())
        }

        fn require_hits(hits: &[bool], minimum: usize) -> Result<usize, String> {
            let measured = hits.iter().filter(|&&hit| hit).count();
            if measured < minimum {
                return Err(format!(
                    "Run is not valid: {measured} kills between commit and answer; need {minimum}."
                ));
            }
            Ok(measured)
        }

        #[test]
        fn comparison_finds_missing_parts_extra_rows_and_wrong_receipts() {
            let home = Home::new();
            let mut process = home.serve();
            let mut peer = Peer::new(&home);
            let files = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
            let path = files.path().join("seat-one.jsonl");
            let mut file = File::create(&path).unwrap_or_else(|error| panic!("{error}"));
            let open = send(
                json!({"op":"open","id":"desk-open","format":"decision","question":"Which desk should we use?","seats":3,"width":1}),
            );
            transmit(&mut peer, &mut file, 0, &open);
            let answer = peer.receive();
            let opened = Answer::from_wire(&answer);
            assert_eq!(opened.exit, 0, "{opened:?}");
            record(&mut file, &Event::Answer(opened));
            let card = peer.ok(json!({"op":"next","word":seat(&answer["data"], 0)}));
            let fact = send(
                json!({"op":"say","code":card["data"]["code"],"head":["fact"],"body":"Desk marker alpha.\n---\nDesk marker beta."}),
            );
            let before = copy_log(&home);
            transmit(&mut peer, &mut file, 1, &fact);
            let mut answer = Answer::from_wire(&peer.receive());
            assert_eq!(answer.exit, 0, "{answer:?}");
            process.kill();
            let after = copy_log(&home);
            let pending = journal(&path);
            assert!(
                !compare(&before.0, &pending, Some(1)).unwrap_or_else(|error| panic!("{error}"))
            );
            assert!(compare(&after.0, &pending, Some(1)).unwrap_or_else(|error| panic!("{error}")));
            let answer_offset = file
                .metadata()
                .unwrap_or_else(|error| panic!("{error}"))
                .len();
            record(&mut file, &Event::Answer(answer.clone()));
            let attempts = journal(&path);
            assert_eq!(compare(&after.0, &attempts, None), Ok(false));
            assert!(compare(&before.0, &attempts, Some(1)).is_err());

            let db = &after.0;
            db.execute_batch("PRAGMA foreign_keys = OFF;")
                .unwrap_or_else(|error| panic!("{error}"));
            assert_eq!(
                db.execute("DELETE FROM entry WHERE act = 'say' AND part = 1", [])
                    .unwrap_or_else(|error| panic!("{error}")),
                1
            );
            assert!(
                compare(db, &attempts, None).is_err(),
                "The missing part was not found"
            );
            let (db, _scratch) = copy_log(&home);
            assert_eq!(db.execute("INSERT INTO entry SELECT talk, n + 1000, run, ord, step, lap, panel, grp, seat, slot, rev + 1, part, act, kind, late, at, used, door, rid, hash, sum, data FROM entry WHERE act = 'say' AND part = 1", []).unwrap_or_else(|error| panic!("{error}")), 1);
            assert!(
                compare(&db, &attempts, None).is_err(),
                "The extra row was not found"
            );

            file.set_len(answer_offset)
                .unwrap_or_else(|error| panic!("{error}"));
            drop(file);
            let mut file = fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap_or_else(|error| panic!("{error}"));
            answer.entry = answer.entry.map(|n| n + 1);
            record(&mut file, &Event::Answer(answer));
            let (db, _scratch) = copy_log(&home);
            assert!(
                compare(&db, &journal(&path), None).is_err(),
                "The wrong receipt was not found"
            );
        }

        struct Size {
            kills: usize,
            talks: usize,
            seats: usize,
            inflight: usize,
            saved: usize,
            hits: usize,
            limit: Duration,
        }

        const SMALL: Size = Size {
            kills: 10,
            talks: 12,
            seats: 5,
            inflight: 8,
            saved: 200,
            hits: 3,
            limit: Duration::from_secs(60),
        };
        const FULL: Size = Size {
            kills: 100,
            talks: 20,
            seats: 50,
            inflight: 16,
            saved: 1000,
            hits: 20,
            limit: Duration::from_secs(300),
        };

        struct Client {
            path: std::path::PathBuf,
            file: File,
        }

        impl Client {
            fn new(dir: &Path, index: usize) -> Self {
                let path = dir.join(format!("client-{index}.jsonl"));
                let file = File::create(&path).unwrap_or_else(|error| panic!("{error}"));
                Self { path, file }
            }
        }

        pub(super) fn committed_request(db: &Connection, call: &Value) -> (String, i64) {
            if call["op"] == "join" {
                let mut fields = string(&call["word"]).split('-');
                let talk = fields.next().unwrap_or_default();
                let seat = fields
                    .next()
                    .and_then(|field| field.strip_prefix('s'))
                    .and_then(|field| field.parse::<i64>().ok())
                    .unwrap_or_default();
                let (count, entry): (i64, Option<i64>) = db.query_row(
                    "SELECT COUNT(*), MIN(n) FROM entry WHERE act = 'join' AND talk = ?1 AND seat = ?2
                     AND json_extract(CAST(data AS TEXT), '$.value.Join') = ?3",
                    (talk, seat, call["family"].as_str()), |row| Ok((row.get(0)?, row.get(1)?)),
                ).unwrap_or_else(|error| panic!("{error}"));
                assert_eq!(count, 1, "No single committed join before the repeat");
                return (talk.into(), entry.unwrap_or_default());
            }
            let request = send(call.clone());
            let saved = rows(db).unwrap_or_else(|error| panic!("{error}"));
            let key =
                Identity::from_send(&request).unwrap_or_else(|| panic!("No request identity"));
            let parts = saved
                .get(&key)
                .unwrap_or_else(|| panic!("No committed {} before the repeat", call["op"]));
            check_parts(&request, parts).unwrap_or_else(|error| panic!("{error}"));
            (parts[0].talk.clone(), parts[0].n)
        }

        fn hold_at(turn: usize, count: usize) -> &'static str {
            if turn >= count {
                return "";
            }
            match turn % 6 {
                0 | 3 => "before_commit",
                1 => "after_commit",
                4 => "before_answer",
                _ => "",
            }
        }

        struct Cut {
            queued: usize,
            report: SyncSender<()>,
        }

        struct Watch(Option<(SyncSender<Cut>, JoinHandle<()>)>);

        impl Watch {
            fn start(probe: Probe, hold: &'static str, end: Instant) -> Self {
                let (send, receive) = mpsc::sync_channel(1);
                let thread = thread::spawn(move || watch_events(&probe, hold, end, &receive));
                Self(Some((send, thread)))
            }

            fn arm(&self, queued: usize) -> Receiver<()> {
                let (report, receive) = mpsc::sync_channel(2);
                let (send, _) = self.0.as_ref().unwrap_or_else(|| panic!("No probe watch"));
                send.try_send(Cut { queued, report })
                    .unwrap_or_else(|error| panic!("Arm cut: {error}"));
                receive
                    .recv_timeout(Duration::from_secs(4))
                    .unwrap_or_else(|error| panic!("Arm cut: {error}"));
                receive
            }
        }

        impl Drop for Watch {
            fn drop(&mut self) {
                if let Some((send, thread)) = self.0.take() {
                    drop(send);
                    drop(thread.join());
                }
            }
        }

        fn event_bytes(socket: &UnixDatagram, bytes: &mut [u8]) -> Option<usize> {
            match socket.recv(bytes) {
                Ok(size) => Some(size),
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    None
                }
                Err(error) => panic!("Read probe event: {error}"),
            }
        }

        fn watch_events(probe: &Probe, hold: &str, end: Instant, receive: &Receiver<Cut>) {
            let mut bytes = [0; 64];
            probe
                .sink
                .set_read_timeout(Some(Duration::from_millis(5)))
                .unwrap_or_else(|error| panic!("{error}"));
            while Instant::now() < end {
                match receive.try_recv() {
                    Ok(cut) => {
                        // The caller has all replies from earlier waves before it arms this cut.
                        probe
                            .sink
                            .set_nonblocking(true)
                            .unwrap_or_else(|error| panic!("{error}"));
                        for i in 0..=256 {
                            if event_bytes(&probe.sink, &mut bytes).is_none() {
                                break;
                            }
                            assert!(i < 256, "Too many events from earlier waves");
                        }
                        probe
                            .sink
                            .set_nonblocking(false)
                            .unwrap_or_else(|error| panic!("{error}"));
                        cut.report
                            .send(())
                            .unwrap_or_else(|error| panic!("{error}"));
                        wait_for_cut(probe, hold, cut);
                        return;
                    }
                    Err(TryRecvError::Disconnected) => return,
                    Err(TryRecvError::Empty) => (),
                }
                if let Some(size) = event_bytes(&probe.sink, &mut bytes)
                    && bytes[..size] == *hold.as_bytes()
                {
                    probe.release(b'c');
                }
            }
        }

        fn wait_for_cut(probe: &Probe, hold: &str, cut: Cut) {
            let end = Instant::now() + Duration::from_secs(3);
            let mut bytes = [0; 64];
            let mut queued = 0;
            let mut at_gate = hold.is_empty();
            while Instant::now() < end {
                if let Some(size) = event_bytes(&probe.sink, &mut bytes) {
                    let event = &bytes[..size];
                    queued += usize::from(event == b"queued");
                    at_gate |= event == hold.as_bytes();
                    if at_gate && queued >= cut.queued {
                        cut.report
                            .send(())
                            .unwrap_or_else(|error| panic!("{error}"));
                        return;
                    }
                }
            }
            panic!(
                "Cut did not reach {hold:?}: queued {queued} of {}",
                cut.queued
            );
        }

        struct Runner<'a> {
            home: Home,
            process: Process,
            watch: Option<Watch>,
            clients: Vec<Client>,
            hits: Vec<bool>,
            wave: u32,
            first_wave: u32,
            earlier_answers: usize,
            sent: usize,
            seed: u32,
            end: Instant,
            size: &'a Size,
        }

        impl Runner<'_> {
            fn check_time(&self) {
                assert!(
                    std::time::Instant::now() < self.end,
                    "Kill run exceeded {:?}",
                    self.size.limit
                );
            }

            fn attempts(&self) -> Vec<Attempt> {
                self.clients
                    .iter()
                    .flat_map(|client| journal(&client.path))
                    .collect()
            }

            fn exchange(&mut self, requests: &[Send]) -> Vec<Value> {
                self.check_time();
                self.wave += 1;
                let mut replies = vec![None; requests.len()];
                let seats = self.size.seats;
                let panel = if seats <= 7 { seats } else { 5 };
                let planned = self.size.talks * (3 * seats + seats.min(12) + panel) - seats;
                let kill = requests.len() >= self.size.inflight
                    && self.hits.len() < self.size.kills
                    && self.sent >= (self.hits.len() + 1) * planned / (self.size.kills + 1);
                if kill {
                    self.interrupt(requests, &mut replies);
                }
                for _ in 0..3 {
                    let pending: Vec<_> = replies
                        .iter()
                        .enumerate()
                        .filter_map(|(index, reply)| reply.is_none().then_some(index))
                        .collect();
                    if pending.is_empty() {
                        break;
                    }
                    let mut peers: Vec<_> = pending
                        .iter()
                        .map(|&i| {
                            let mut peer = Peer::new(&self.home);
                            transmit(
                                &mut peer,
                                &mut self.clients[i].file,
                                self.wave,
                                &requests[i],
                            );
                            (i, peer)
                        })
                        .collect();
                    for (i, peer) in &mut peers {
                        replies[*i] = self.take_answer(*i, peer);
                    }
                }
                self.sent += requests.len();
                replies
                    .into_iter()
                    .map(|answer| {
                        answer.unwrap_or_else(|| panic!("Request had no answer after restart"))
                    })
                    .collect()
            }

            fn take_answer(&mut self, index: usize, peer: &mut Peer) -> Option<Value> {
                let mut line = String::new();
                match peer.0.read_line(&mut line) {
                    Ok(0) => None,
                    Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => None,
                    Err(error) => panic!("Read answer: {error}"),
                    Ok(_) if !line.ends_with('\n') => None,
                    Ok(_) => {
                        let value = serde_json::from_str(&line)
                            .unwrap_or_else(|error| panic!("{error}: {line}"));
                        let answer = Answer::from_wire(&value);
                        record(&mut self.clients[index].file, &Event::Answer(answer));
                        Some(value)
                    }
                }
            }

            fn interrupt(&mut self, requests: &[Send], replies: &mut [Option<Value>]) {
                let turn = self.hits.len();
                let hold = hold_at(turn, self.size.kills);
                let mut peers: Vec<_> =
                    (0..requests.len()).map(|_| Peer::new(&self.home)).collect();
                let queued = if hold.is_empty() {
                    self.seed = self
                        .seed
                        .wrapping_mul(1_664_525)
                        .wrapping_add(1_013_904_223);
                    1 + self.seed as usize % (requests.len() - self.size.inflight + 1)
                } else {
                    requests.len()
                };
                let ready = self
                    .watch
                    .as_ref()
                    .unwrap_or_else(|| panic!("No probe watch"))
                    .arm(queued);
                for (i, (request, peer)) in requests.iter().zip(&mut peers).enumerate() {
                    transmit(peer, &mut self.clients[i].file, self.wave, request);
                }
                ready
                    .recv_timeout(Duration::from_secs(4))
                    .unwrap_or_else(|error| panic!("Cut {turn} at {hold}: {error}"));
                self.process.kill();
                drop(self.watch.take());
                for (i, peer) in peers.iter_mut().enumerate() {
                    replies[i] = self.take_answer(i, peer);
                }
                let (db, _scratch) = copy_log(&self.home);
                let attempts = self.attempts();
                let hit = compare(&db, &attempts, Some(self.wave))
                    .unwrap_or_else(|error| panic!("Cut {turn} at {hold}: {error}"));
                self.earlier_answers += attempts
                    .iter()
                    .filter(|attempt| {
                        (self.first_wave..self.wave).contains(&attempt.wave)
                            && attempt
                                .answer
                                .as_ref()
                                .is_some_and(|answer| answer.exit == 0)
                    })
                    .map(|attempt| &attempt.request.key)
                    .collect::<BTreeSet<_>>()
                    .len();
                self.hits.push(hit);
                let hold = hold_at(self.hits.len(), self.size.kills);
                let (probe, process) = restart(&self.home, hold);
                self.process = process;
                self.watch = Some(Watch::start(probe, hold, self.end));
                self.wave += 1;
                self.first_wave = self.wave;
                self.check_time();
            }
        }

        struct Talk {
            data: Value,
            ruling: bool,
            stopped: bool,
            ordered: bool,
            finished: bool,
        }

        impl Talk {
            fn id(&self) -> &str {
                string(&self.data["talk"])
            }

            fn work(&mut self, peer: &mut Peer, index: usize, wave: u32) -> Vec<Send> {
                let view = peer.ok(json!({"op":"due","talk":self.id(),"json":true}));
                let due = &view["data"];
                let step = due["step"].as_u64().unwrap_or_default();
                let seats = due["seats"]
                    .as_array()
                    .unwrap_or_else(|| panic!("No seats: {due}"));
                if due["ruling"] == true && self.ruling {
                    self.ruling = false;
                    return vec![send(
                        json!({"op":"rule","talk":self.id(),"lead":self.data["lead"],"id":format!("rule-{index}"),"run":due["run"],"choice":"A","reason":format!("Ruling marker {index}.")}),
                    )];
                }
                if self.stopped || seats.is_empty() {
                    self.finished = true;
                    return vec![];
                }
                let lead = &self.data["lead"];
                if index == 1 && step == 5 {
                    self.stopped = true;
                    return vec![send(
                        json!({"op":"stop","talk":self.id(),"lead":lead,"id":format!("stop-{index}"),"reason":format!("Closed deck marker {index}.")}),
                    )];
                }
                if index.is_multiple_of(3)
                    && !self.ordered
                    && step == 3
                    && due["answered"].as_u64().unwrap_or_default() > 0
                {
                    self.ordered = true;
                    return vec![send(
                        json!({"op":"order","talk":self.id(),"lead":self.data["lead"],"id":format!("order-{index}"),"text":format!("Review marker {index} again."),"from":"first_vote"}),
                    )];
                }
                let seats = if index.is_multiple_of(3) && !self.ordered && step == 3 {
                    &seats[..seats.len().min(1)]
                } else {
                    seats.as_slice()
                };
                seats
                    .iter()
                    .map(|seat_id| {
                        let n = seat_id
                            .as_u64()
                            .unwrap_or_else(|| panic!("No seat: {seat_id}"));
                        let card =
                            peer.ok(json!({"op":"next","word":seat(&self.data,n as usize - 1)}));
                        let mark = format!("Deck marker {index} {wave} {n}");
                        let (head, body) = match step {
                            1 => (json!(["fact"]), format!("{mark} alpha.\n---\n{mark} beta.")),
                            2 | 4 => (json!(["pass"]), String::new()),
                            3 | 5 => (json!(["score", "A=8", "B=3"]), format!("{mark}.")),
                            _ => panic!("Unexpected step: {due}"),
                        };
                        send(
                            json!({"op":"say","code":card["data"]["code"],"head":head,"body":body}),
                        )
                    })
                    .collect()
            }
        }

        fn kill_run(size: &Size) {
            let home = Home::new();
            let end = Instant::now() + size.limit;
            let hold = hold_at(0, size.kills);
            let (probe, process) = Probe::start(&home, hold);
            let scratch = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
            let seed = 0x1248_35ac;
            eprintln!("Kill seed: {seed}");
            let mut run = Runner {
                home,
                process,
                watch: Some(Watch::start(probe, hold, end)),
                clients: (0..size.inflight * 2)
                    .map(|i| Client::new(scratch.path(), i))
                    .collect(),
                hits: Vec::new(),
                wave: 0,
                first_wave: 1,
                earlier_answers: 0,
                sent: 0,
                seed,
                end,
                size,
            };
            let open: Vec<_> = (0..size.talks).map(|i| {
                send(json!({"op":"open","id":format!("open-{i}"),"format":"decision","question":format!("Which deck should team {i} use?"),"options":["Upper deck","Lower deck"],"seats":size.seats,"width":1,"ruling":i % 4 == 0}))
            }).collect();
            let mut talks: Vec<_> = run
                .exchange(&open)
                .into_iter()
                .enumerate()
                .map(|(i, answer)| {
                    assert_eq!(answer["exit"], 0, "{answer}");
                    Talk {
                        data: answer["data"].clone(),
                        ruling: i % 4 == 0,
                        stopped: false,
                        ordered: false,
                        finished: false,
                    }
                })
                .collect();
            for _ in 0..32 {
                run.check_time();
                let mut peer = Peer::new(&run.home);
                let wave = run.wave;
                let mut work: Vec<_> = talks
                    .iter_mut()
                    .enumerate()
                    .filter(|(_, talk)| !talk.finished)
                    .map(|(i, talk)| talk.work(&mut peer, i, wave).into_iter())
                    .collect();
                for _ in 0..=size.seats * size.talks {
                    let batch: Vec<_> = (0..run.clients.len())
                        .map_while(|i| {
                            let count = work.len();
                            (0..count).find_map(|shift| work[(i + shift) % count].next())
                        })
                        .collect();
                    if batch.is_empty() {
                        break;
                    }
                    for answer in run.exchange(&batch) {
                        assert_eq!(answer["exit"], 0, "{answer}");
                    }
                }
                if talks.iter().all(|talk| talk.finished) {
                    break;
                }
            }
            assert!(
                talks.iter().all(|talk| talk.finished),
                "Some talks did not finish"
            );
            assert_eq!(
                run.hits.len(),
                size.kills,
                "The run did not have enough kills"
            );
            let hits = require_hits(&run.hits, size.hits).unwrap_or_else(|error| panic!("{error}"));
            let (db, _scratch) = copy_log(&run.home);
            let attempts = run.attempts();
            assert_eq!(compare(&db, &attempts, None), Ok(false));
            let saved = rows(&db).unwrap_or_else(|error| panic!("{error}")).len();
            eprintln!(
                "{hits} kills between commit and answer; {saved} saved acts; {} earlier answers across the cuts",
                run.earlier_answers
            );
            assert!(
                run.earlier_answers > 0,
                "No cut tested earlier answers from the same process"
            );
            assert!(saved >= size.saved, "Only {saved} saved acts");
            let mut peer = Peer::new(&run.home);
            for talk in &talks {
                let result = peer.ok(json!({"op":"result","talk":talk.id(),"json":true}));
                let data: Vec<u8> = db.query_row("SELECT data FROM entry WHERE talk = ?1 AND kind = 'result' ORDER BY n DESC LIMIT 1", [talk.id()], |row| row.get(0)).unwrap_or_else(|error| panic!("No result for {}: {error}", talk.id()));
                let row: Value =
                    serde_json::from_slice(&data).unwrap_or_else(|error| panic!("{error}"));
                for field in ["outcome", "first", "last", "ruling"] {
                    assert_eq!(result["data"][field], row["value"]["Result"][field]);
                }
            }
            peer.ok(json!({"op":"verify"}));
            run.check_time();
        }

        #[test]
        fn saved_acts_survive_process_kills() {
            kill_run(&SMALL);
        }

        #[test]
        #[ignore = "Extended process crash run"]
        fn saved_acts_survive_one_hundred_process_kills() {
            kill_run(&FULL);
        }

        #[test]
        fn before_commit_cuts_do_not_meet_the_hit_minimum() {
            assert!(require_hits(&[false; 10], 3).is_err());
            assert_eq!(require_hits(&[false, true, true, false, true], 3), Ok(3));
        }
    }

    mod repeats {
        use super::*;
        use std::path::Path;

        struct Hall {
            home: Home,
            process: Process,
        }

        impl Hall {
            fn new() -> Self {
                let home = Home::new();
                let process = home.serve();
                Self { home, process }
            }

            fn call(&self, call: &Value) -> Value {
                Peer::new(&self.home).call("agent", call.clone())
            }

            fn ok(&self, call: &Value) -> Value {
                let answer = self.call(call);
                assert_eq!(answer["exit"], 0, "{answer}");
                answer
            }

            /// Stop the process and wait until it is gone. A client can have started it, and until
            /// its end it holds the lock, so a new process would end at once.
            fn quit(&mut self) {
                let server = self
                    .home
                    .server_pid()
                    .unwrap_or_else(|| panic!("no process"));
                let mut peer = Peer::raw(&self.home);
                assert_eq!(peer.receive()["protocol"], PROTOCOL);
                peer.send(json!({"protocol":PROTOCOL,"stop":{"door":"terminal"}}));
                assert_eq!(peer.receive()["exit"], 0);
                assert!(self.process.wait().success());
                assert!(wait_until(|| test_kill_process(server).is_err()));
            }

            fn start(&mut self, hold: &str) -> Probe {
                let (probe, process) = restart(&self.home, hold);
                self.process = process;
                probe
            }

            fn count(&self, talk: &str) -> i64 {
                let (db, _dir) = kills::copy_log(&self.home);
                db.query_row(
                    "SELECT COUNT(*) FROM entry WHERE talk = ?1",
                    [talk],
                    |row| row.get(0),
                )
                .unwrap_or_else(|error| panic!("{error}"))
            }

            fn interrupted(&mut self, request: &Value) -> Value {
                self.quit();
                let probe = self.start("before_answer");
                let mut peer = Peer::new(&self.home);
                submit(&mut peer, request);
                probe.event("before_answer");
                self.process.kill();
                assert_closed(&mut peer);
                let (db, _dir) = kills::copy_log(&self.home);
                let (talk, entry) = kills::committed_request(&db, request);
                let count: i64 = db
                    .query_row(
                        "SELECT COUNT(*) FROM entry WHERE talk = ?1",
                        [&talk],
                        |row| row.get(0),
                    )
                    .unwrap_or_else(|error| panic!("{error}"));
                self.start("");
                let answer = self.ok(request);
                if request["op"] == "join" {
                    assert!(
                        kills::string(&answer["text"]).starts_with("You joined."),
                        "{answer}"
                    );
                } else {
                    assert_eq!(receipt(&answer), Some(entry), "{answer}");
                }
                if request["op"] == "open" {
                    assert_eq!(answer["data"]["talk"], talk);
                }
                assert_eq!(self.count(&talk), count, "The repeat saved a row");
                answer
            }
        }

        fn submit(peer: &mut Peer, call: &Value) {
            peer.send(json!({"door":"agent","call":call}));
        }

        fn assert_closed(peer: &mut Peer) {
            let mut line = String::new();
            match peer.0.read_line(&mut line) {
                Ok(0) => (),
                Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => (),
                other => panic!("An answer left before the gate: {other:?}: {line}"),
            }
        }

        fn opened(id: &str, seats: usize, ruling: bool) -> Value {
            json!({"op":"open","id":id,"format":"decision","question":format!("Which route should {id} use?"),
                "options":["North road","South road"],"seats":seats,"width":1,"ruling":ruling})
        }

        fn talk_id(talk: &Value) -> &str {
            kills::string(&talk["talk"])
        }

        fn due(hall: &Hall, talk: &Value) -> Value {
            hall.ok(&json!({"op":"due","talk":talk_id(talk),"json":true}))["data"].clone()
        }

        fn say(hall: &Hall, talk: &Value, n: usize, head: Value, body: &str) -> Value {
            let card = hall.ok(&json!({"op":"next","word":seat(talk,n - 1)}));
            assert!(card["data"]["code"].is_string(), "{card}");
            json!({"op":"say","code":card["data"]["code"],"head":head,"body":body})
        }

        fn ballot(hall: &Hall, talk: &Value, n: usize) -> Value {
            say(
                hall,
                talk,
                n,
                json!(["score", "A=8", "B=3"]),
                "A north road has fewer turns.",
            )
        }

        fn order(talk: &Value, id: &str, from: Option<&str>) -> Value {
            json!({"op":"order","id":id,"talk":talk_id(talk),"text":"Use the shorter road.","from":from,"lead":talk["lead"]})
        }

        fn fill(hall: &Hall, talk: &Value, step: u64) {
            for _ in 0..2 {
                let state = due(hall, talk);
                if state["step"] != step || state["ruling"] == true {
                    break;
                }
                let seats = state["holding"]
                    .as_array()
                    .unwrap_or_else(|| panic!("{state}"));
                if seats.is_empty() {
                    break;
                }
                for n in seats
                    .iter()
                    .map(|n| n.as_u64().unwrap_or_default() as usize)
                {
                    let call = match step {
                        1 => say(
                            hall,
                            talk,
                            n,
                            json!(["fact"]),
                            &format!("Road marker {n} is visible."),
                        ),
                        2 | 4 => say(hall, talk, n, json!(["pass"]), ""),
                        3 | 5 => ballot(hall, talk, n),
                        _ => panic!("Unexpected step: {state}"),
                    };
                    hall.ok(&call);
                }
            }
        }

        fn receipt(value: &Value) -> Option<i64> {
            kills::Answer::from_wire(value).entry
        }

        struct Seen {
            call: Value,
            answer: Value,
        }

        impl Seen {
            fn save(hall: &mut Hall, call: Value) -> Self {
                let answer = hall.interrupted(&call);
                Self { call, answer }
            }

            fn check(&self, hall: &Hall, talk: &Value) {
                let count = hall.count(talk_id(talk));
                let answer = hall.ok(&self.call);
                assert_eq!(receipt(&answer), receipt(&self.answer), "{answer}");
                assert_eq!(hall.count(talk_id(talk)), count, "The repeat saved a row");
            }
        }

        #[test]
        fn repeats_find_the_saved_entry_after_a_cut_close_and_end() {
            let mut hall = Hall::new();
            let opened = Seen::save(&mut hall, opened("harbor", 3, true));
            let talk = opened.answer["data"].clone();
            let join = Seen::save(
                &mut hall,
                json!({"op":"join","word":seat(&talk,0),"family":"river"}),
            );
            let order = Seen::save(&mut hall, order(&talk, "harbor-order", None));
            let fact_call = say(
                &hall,
                &talk,
                1,
                json!(["fact"]),
                "There is a flag beside the harbor.",
            );
            let fact = Seen::save(&mut hall, fact_call);
            fill(&hall, &talk, 1);
            fact.check(&hall, &talk);
            let option_call = say(&hall, &talk, 1, json!(["option"]), "Follow the river road.");
            let option = Seen::save(&mut hall, option_call);
            let pass_call = say(&hall, &talk, 2, json!(["pass"]), "");
            let pass = Seen::save(&mut hall, pass_call);
            fill(&hall, &talk, 2);
            for seen in [&option, &pass] {
                seen.check(&hall, &talk);
            }
            let scores = json!(["score", "A=8", "B=3", "C=4"]);
            let score_call = say(&hall, &talk, 1, scores.clone(), "The road is wide.");
            let score = Seen::save(&mut hall, score_call);
            hall.ok(&say(
                &hall,
                &talk,
                1,
                json!(["score", "A=9", "B=4", "C=5"]),
                "A second map confirms it.",
            ));
            score.check(&hall, &talk);
            for n in [2, 3] {
                hall.ok(&say(&hall, &talk, n, scores.clone(), "The road is wide."));
            }
            score.check(&hall, &talk);
            let objection_call = say(
                &hall,
                &talk,
                1,
                json!(["objection", "--to", "A"]),
                "The bridge has a low rail.",
            );
            let objection = Seen::save(&mut hall, objection_call);
            for n in [2, 3] {
                hall.ok(&say(&hall, &talk, n, json!(["pass"]), ""));
            }
            objection.check(&hall, &talk);
            let target = format!("e{}", receipt(&objection.answer).unwrap_or_default());
            let state = due(&hall, &talk);
            let n = state["holding"][0].as_u64().unwrap_or_default() as usize;
            assert_ne!(n, 0, "{state}");
            let answer_call = say(
                &hall,
                &talk,
                n,
                json!(["answer", "--to", target]),
                "The map shows a new rail.",
            );
            let answer = Seen::save(&mut hall, answer_call);
            fill(&hall, &talk, 4);
            answer.check(&hall, &talk);
            for n in [1, 2, 3] {
                hall.ok(&say(&hall, &talk, n, scores.clone(), "The road is wide."));
            }
            let rule = Seen::save(
                &mut hall,
                json!({"op":"rule","id":"harbor-pick","talk":talk_id(&talk),"run":0,"choice":"A","reason":"The harbor stays open.","lead":talk["lead"]}),
            );
            for seen in [
                &opened, &join, &order, &fact, &option, &pass, &score, &objection, &answer, &rule,
            ] {
                seen.check(&hall, &talk);
            }
            let second = hall.ok(&self::opened("station", 3, false))["data"].clone();
            let stop = Seen::save(
                &mut hall,
                json!({"op":"stop","id":"station-stop","talk":talk_id(&second),"reason":"The station has closed.","lead":second["lead"]}),
            );
            stop.check(&hall, &second);
            hall.ok(&json!({"op":"verify"}));
        }

        #[test]
        fn a_used_code_wins_over_a_new_order_and_other_content() {
            let hall = Hall::new();
            let talk = hall.ok(&opened("mesa", 3, false))["data"].clone();
            let id = talk_id(&talk);
            let saved = say(
                &hall,
                &talk,
                1,
                json!(["fact"]),
                "The first trail has a sign.",
            );
            let stale = say(
                &hall,
                &talk,
                2,
                json!(["fact"]),
                "The second trail has a sign.",
            );
            let first = hall.ok(&saved);
            hall.ok(&order(&talk, "mesa-order", None));
            let count = hall.count(id);
            assert_eq!(receipt(&hall.ok(&saved)), receipt(&first));
            let refusal = hall.call(&stale);
            assert_eq!(refusal["exit"], 4, "{refusal}");
            assert!(kills::string(&refusal["text"]).contains("Order 1 is new"));
            let mut changed = saved;
            changed["body"] = json!("A rival seat tries a different text.");
            assert_eq!(receipt(&hall.ok(&changed)), receipt(&first));
            assert_eq!(hall.count(id), count);
            let mut changed = order(&talk, "mesa-order", None);
            changed["text"] = json!("Another road looks wider.");
            let reply = hall.ok(&changed);
            assert!(kills::string(&reply["text"]).contains("Use the shorter road."));
            assert_eq!(hall.count(id), count);
        }

        fn force_order(final_vote: bool, act_first: bool, one_batch: bool) {
            let mut hall = Hall::new();
            let talk = hall.ok(&opened("harbor", 3, false))["data"].clone();
            for step in 1..=if final_vote { 4 } else { 2 } {
                fill(&hall, &talk, step);
            }
            if final_vote {
                for n in [1, 2] {
                    hall.ok(&ballot(&hall, &talk, n));
                }
            }
            let vote = ballot(&hall, &talk, 3);
            let order = order(&talk, "harbor-order", None);
            let [first, second] = if act_first {
                [&vote, &order]
            } else {
                [&order, &vote]
            };
            hall.quit();
            let probe = hall.start("before_commit");
            let [mut anchor, mut a, mut b] = std::array::from_fn(|_| Peer::new(&hall.home));
            submit(&mut anchor, &opened("anchor", 3, false));
            probe.event("queued");
            probe.event("before_commit");
            submit(&mut a, first);
            probe.event("queued");
            if one_batch {
                submit(&mut b, second);
                probe.event("queued");
            }
            probe.release(b'c');
            assert_eq!(anchor.receive()["exit"], 0);
            probe.event("before_commit");
            probe.release(b'c');
            let a = a.receive();
            if !one_batch {
                submit(&mut b, second);
                probe.event("queued");
                probe.event("before_commit");
                probe.release(b'c');
            }
            let b = b.receive();
            let (vote, order) = if act_first { (a, b) } else { (b, a) };
            assert_eq!(vote["exit"], if act_first { 0 } else { 4 }, "{vote}");
            assert_eq!(
                order["exit"],
                if final_vote && act_first { 3 } else { 0 },
                "{order}"
            );
            let (db, _dir) = kills::copy_log(&hall.home);
            let id = talk_id(&talk);
            let ballots: Vec<i64> = db.prepare("SELECT n FROM entry WHERE talk = ?1 AND act = 'say' AND kind = 'score' AND seat = 3 AND step = ?2").unwrap_or_else(|error| panic!("{error}"))
                .query_map((id, if final_vote { 5 } else { 3 }), |row| row.get(0)).unwrap_or_else(|error| panic!("{error}"))
                .map(|row| row.unwrap_or_else(|error| panic!("{error}"))).collect();
            assert_eq!(ballots, receipt(&vote).into_iter().collect::<Vec<_>>());
            if final_vote && act_first {
                assert!(kills::string(&order["text"]).contains("hall result"));
                let answer = hall.ok(&json!({"op":"result","talk":id,"json":true}));
                assert_eq!(
                    answer["data"]["last"]["counted"].as_array().map(Vec::len),
                    Some(3)
                );
            } else {
                let state = due(&hall, &talk);
                assert_due_all(&state, 3);
                assert_eq!(state["answered"], 0);
                assert_eq!(state["run"], 1);
                let saved_order = receipt(&order).unwrap_or_default();
                if act_first {
                    assert!(ballots[0] < saved_order);
                }
                let restart: i64 = db
                    .query_row(
                        "SELECT n FROM entry WHERE talk = ?1 AND run = 1 AND kind = 'start'",
                        [id],
                        |row| row.get(0),
                    )
                    .unwrap_or_else(|error| panic!("{error}"));
                assert_eq!(restart, saved_order + 1);
            }
        }

        fn assert_due_all(state: &Value, count: usize) {
            let seats = state["seats"]
                .as_array()
                .unwrap_or_else(|| panic!("{state}"));
            assert_eq!(seats.len(), count, "{state}");
            assert!((1..=count).all(|n| seats.contains(&json!(n))), "{state}");
        }

        fn pending_open(dir: &Path) -> Vec<std::path::PathBuf> {
            std::fs::read_dir(dir)
                .unwrap_or_else(|error| panic!("{error}"))
                .take(1000)
                .map(|entry| entry.unwrap_or_else(|error| panic!("{error}")))
                .filter(|entry| entry.file_name().to_string_lossy().starts_with(".open-"))
                .map(|entry| entry.path())
                .collect()
        }

        fn client(home: &Home, args: &[&str], input: &str) -> (Process, tempfile::NamedTempFile) {
            use std::io::Seek;
            let mut body = tempfile::tempfile().unwrap_or_else(|error| panic!("{error}"));
            body.write_all(input.as_bytes())
                .unwrap_or_else(|error| panic!("{error}"));
            body.rewind().unwrap_or_else(|error| panic!("{error}"));
            let output = tempfile::NamedTempFile::new().unwrap_or_else(|error| panic!("{error}"));
            let process = home
                .command(args)
                .stdin(body)
                .stdout(output.reopen().unwrap_or_else(|error| panic!("{error}")))
                .spawn()
                .unwrap_or_else(|error| panic!("{error}"));
            (Process(process), output)
        }

        fn client_answer(process: &mut Process, path: &Path) -> Value {
            assert!(process.wait().success());
            let bytes = std::fs::read(path).unwrap_or_else(|error| panic!("{error}"));
            serde_json::from_slice(&bytes).unwrap_or_else(|error| panic!("{error}"))
        }

        fn only_open(home: &Home) -> (String, i64) {
            let (db, _dir) = kills::copy_log(home);
            let n: i64 = db
                .query_row("SELECT COUNT(*) FROM entry WHERE act = 'open'", [], |row| {
                    row.get(0)
                })
                .unwrap_or_else(|error| panic!("{error}"));
            assert_eq!(n, 1);
            db.query_row("SELECT talk, n FROM entry WHERE act = 'open'", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap_or_else(|error| panic!("{error}"))
        }

        #[test]
        fn a_left_open_file_replays_the_receipt_with_or_without_an_ended_talk() {
            for end_first in [false, true] {
                let mut hall = Hall::new();
                hall.quit();
                let probe = hall.start("before_answer");
                let args = [
                    "--json",
                    "open",
                    "decision",
                    "Which stamp should we use?",
                    "--seats",
                    "3",
                ];
                let (mut client, _) = client(&hall.home, &args, "");
                probe.event("before_answer");
                client.kill();
                assert_eq!(
                    pending_open(&hall.home.path).len(),
                    1,
                    "The client did not leave its request file"
                );
                let (id, n) = only_open(&hall.home);
                probe.release(b'c');
                if end_first {
                    let mut peer = Peer::new(&hall.home);
                    peer.send(
                        json!({"door":"terminal","call":{"op":"stop","talk":id,"id":"stamp-stop"}}),
                    );
                    probe.event("before_answer");
                    probe.release(b'c');
                    assert_eq!(peer.receive()["exit"], 0);
                }
                hall.quit();
                hall.start("");
                let answer = hall.home.run(&args);
                assert!(answer.status.success(), "{}", support::text(&answer.stderr));
                let answer: Value = serde_json::from_slice(&answer.stdout)
                    .unwrap_or_else(|error| panic!("{error}"));
                assert_eq!(answer["data"]["talk"], id);
                assert_eq!(receipt(&answer), Some(n));
                assert_eq!(only_open(&hall.home), (id, n));
                assert!(pending_open(&hall.home.path).is_empty());
            }
        }

        #[test]
        fn real_clients_recover_an_open_and_a_say_after_the_process_dies() {
            let mut hall = Hall::new();
            hall.quit();
            let probe = hall.start("after_commit");
            let (mut child, output) = client(
                &hall.home,
                &[
                    "--json",
                    "open",
                    "decision",
                    "Which yard should we use?",
                    "--seats",
                    "3",
                ],
                "",
            );
            probe.event("after_commit");
            hall.process.kill();
            let (id, n) = only_open(&hall.home);
            hall.start("");
            let answer = client_answer(&mut child, output.path());
            assert_eq!(receipt(&answer), Some(n));
            assert_eq!(answer["data"]["talk"], id);
            assert_eq!(only_open(&hall.home), (id, n));
            let talk = answer["data"].clone();
            let call = say(&hall, &talk, 1, json!(["fact"]), "The yard has a bench.");
            hall.quit();
            let probe = hall.start("after_commit");
            let code = kills::string(&call["code"]);
            let (mut child, output) = client(
                &hall.home,
                &["--json", "say", code, "fact"],
                "The yard has a bench.",
            );
            probe.event("after_commit");
            hall.process.kill();
            hall.start("");
            let answer = client_answer(&mut child, output.path());
            assert_eq!(receipt(&answer), receipt(&hall.ok(&call)));
            let (db, _dir) = kills::copy_log(&hall.home);
            let rows: (i64, i64) = db
                .query_row(
                    "SELECT COUNT(*), MIN(n) FROM entry WHERE act = 'say' AND kind = 'fact'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap_or_else(|error| panic!("{error}"));
            assert_eq!((1, receipt(&answer).unwrap_or_default()), rows);
        }

        fn race_round(hall: &Hall, talks: &[Value], round: u32) -> (usize, usize) {
            let cards: Vec<Vec<_>> = talks
                .iter()
                .map(|talk| {
                    (0..50)
                        .map(|n| {
                            let mut peer = Peer::new(&hall.home);
                            submit(&mut peer, &json!({"op":"next","word":seat(talk,n)}));
                            peer
                        })
                        .collect()
                })
                .collect();
            let mut ballots: Vec<Vec<_>> = cards
                .into_iter()
                .map(|cards| {
                    cards
                        .into_iter()
                        .map(|mut peer| {
                            let card = peer.receive();
                            assert_eq!(card["exit"], 0, "{card}");
                            assert!(card["data"]["code"].is_string(), "{card}");
                            let call = json!({"op":"say","code":card["data"]["code"],
                        "head":["score","A=8","B=3"],"body":"A north road has fewer turns."});
                            (peer, call)
                        })
                        .collect()
                })
                .collect();
            let mut orders: Vec<_> = talks
                .iter()
                .map(|talk| {
                    let retire = (round > 1).then_some(round - 1);
                    (
                        Peer::new(&hall.home),
                        json!({"op":"order","id":format!("race-{round}"),"talk":talk_id(talk),
                            "text":format!("Check road marker {round} again."),"from":"first_vote","retire":retire}),
                    )
                })
                .collect();
            std::thread::scope(|scope| {
                let mut starts = Vec::new();
                for calls in ballots.iter_mut().chain(std::iter::once(&mut orders)) {
                    let (start, waiting) = std::sync::mpsc::sync_channel::<()>(1);
                    starts.push(start);
                    scope.spawn(move || {
                        waiting
                            .recv_timeout(Duration::from_secs(3))
                            .unwrap_or_else(|error| panic!("{error}"));
                        for (peer, call) in calls {
                            let door = if call["op"] == "order" {
                                "terminal"
                            } else {
                                "agent"
                            };
                            peer.send(json!({"door":door,"call":call}));
                        }
                    });
                }
                for start in starts {
                    start.send(()).unwrap_or_else(|error| panic!("{error}"));
                }
            });
            for (peer, _) in &mut orders {
                let answer = peer.receive();
                assert_eq!(answer["exit"], 0, "{answer}");
            }
            let replies: Vec<Vec<_>> = ballots
                .into_iter()
                .map(|calls| {
                    calls
                        .into_iter()
                        .map(|(mut peer, _)| peer.receive())
                        .collect()
                })
                .collect();
            let (db, _dir) = kills::copy_log(&hall.home);
            let mut accepted = 0;
            let mut refused = 0;
            for (talk, replies) in talks.iter().zip(replies) {
                let state = due(hall, talk);
                assert_due_all(&state, 50);
                assert_eq!(state["run"], round);
                assert_eq!(state["answered"], 0);
                for (i, answer) in replies.into_iter().enumerate() {
                    let saved: (i64, Option<i64>) = db.query_row("SELECT COUNT(*), MIN(n) FROM entry WHERE talk = ?1 AND run = ?2 AND step = 3 AND seat = ?3 AND act = 'say'", (talk_id(talk), round - 1, i as i64 + 1), |row| Ok((row.get(0)?, row.get(1)?)))
                        .unwrap_or_else(|error| panic!("{error}"));
                    match answer["exit"].as_u64() {
                        Some(0) => {
                            assert_eq!((1, receipt(&answer)), saved);
                            accepted += 1;
                        }
                        Some(4) => {
                            assert_eq!((0, None), saved);
                            refused += 1;
                        }
                        _ => panic!("{answer}"),
                    }
                }
            }
            (accepted, refused)
        }

        fn race(rounds: u32) -> (usize, usize) {
            let end = std::time::Instant::now() + Duration::from_secs(300);
            let hall = Hall::new();
            let talks: Vec<_> = (0..4)
                .map(|i| {
                    let talk = hall.ok(&opened(&format!("team-{i}"), 50, false))["data"].clone();
                    for step in [1, 2] {
                        fill(&hall, &talk, step);
                    }
                    talk
                })
                .collect();
            let (mut accepted, mut refused) = (0, 0);
            for round in 1..=rounds {
                assert!(std::time::Instant::now() < end, "The ballot race timed out");
                let (saved, rejected) = race_round(&hall, &talks, round);
                accepted += saved;
                refused += rejected;
            }
            assert!(std::time::Instant::now() < end, "The ballot race timed out");
            eprintln!("Ballot race: {accepted} saved; {refused} refused");
            (accepted, refused)
        }

        #[test]
        fn four_orders_reset_two_hundred_ballots() {
            let (accepted, refused) = race(2);
            assert_eq!(accepted + refused, 400);
        }

        #[test]
        #[ignore = "Extended ballot race"]
        fn four_orders_reset_two_hundred_ballots_for_fifty_rounds() {
            let (accepted, refused) = race(50);
            assert_eq!(accepted + refused, 10_000);
            assert!(accepted > 0 && refused > 0, "The race needs both outcomes");
        }

        #[test]
        fn order_and_ballot_use_the_queue_order_in_one_and_two_batches() {
            for final_vote in [false, true] {
                for act_first in [false, true] {
                    for one_batch in [false, true] {
                        force_order(final_vote, act_first, one_batch);
                    }
                }
            }
        }
    }

    #[test]
    fn the_reserve_serves_controls_and_closes_after_busy() {
        let home = Home::new();
        let (_, mut process) = Probe::start(&home, "reserve_one");
        // The start check can hold the only normal slot until the process sees it close.
        let mut normal = None;
        assert!(support::wait_until(|| {
            let mut peer = Peer::new(&home);
            let open = peer.call("agent", json!({"op":"serve"}))["exit"] == 0;
            normal = open.then_some(peer);
            open
        }));
        let mut normal = normal.unwrap_or_else(|| panic!("No normal place."));
        let data = open(&mut normal, false, "reserve-open");
        let talk = talk_value(&data);
        let mut reserved = Peer::new(&home);
        let order = reserved.call(
            "terminal",
            json!({"op":"order","talk":talk,"id":"reserve-order","text":"Use the quiet room."}),
        );
        assert_eq!(order["exit"], 0, "{order}");
        let run = reserved.call("terminal", json!({"op":"run","talk":talk}));
        assert_eq!(run["exit"], 0, "{run}");
        assert_eq!(run["data"]["seats"], 3);
        assert_eq!(run["data"]["width"], 1);
        let stop = reserved.call(
            "terminal",
            json!({"op":"stop","talk":talk,"id":"reserve-stop"}),
        );
        assert_eq!(stop["exit"], 0, "{stop}");
        let busy = reserved.call("agent", json!({"op":"serve"}));
        assert_eq!(busy["exit"], 5, "{busy}");
        assert_eq!(
            busy["text"],
            "The hall is busy. Run the same command again."
        );
        assert!(
            reserved
                .0
                .fill_buf()
                .unwrap_or_else(|error| panic!("{error}"))
                .is_empty(),
            "Expected the connection to close after the busy answer."
        );

        let mut stop = Peer::raw(&home);
        assert_eq!(stop.receive()["protocol"], PROTOCOL);
        stop.send(json!({"protocol":73,"stop":{"door":"terminal"}}));
        assert_eq!(stop.receive()["exit"], 0);
        assert!(process.wait().success());
        drop(normal);
    }

    #[test]
    fn the_process_binds_before_replay_and_answers_after_it() {
        let home = Home::new();
        let (probe, _process) = Probe::boot(&home, "before_replay");
        probe.event("before_replay");
        let mut peer = Peer::raw(&home);
        peer.send(json!({"protocol":PROTOCOL}));
        peer.send(json!({"door":"agent","call":{"op":"serve"}}));
        peer.0
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap_or_else(|error| panic!("{error}"));
        assert!(peer.0.fill_buf().is_err());
        probe.release(b'c');
        peer.0
            .get_mut()
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(peer.receive()["protocol"], PROTOCOL);
        assert_eq!(peer.receive()["exit"], 0);
    }

    #[test]
    fn three_hundred_clients_can_wait_for_the_replay() {
        const CLIENTS: usize = 300;
        // A Mac can permit only 256 open files.
        let mut files = getrlimit(Resource::Nofile);
        if files.current.is_some_and(|now| now < 1024) {
            files.current = Some(1024);
            setrlimit(Resource::Nofile, files).unwrap_or_else(|error| panic!("{error}"));
        }
        let home = Home::new();
        let (probe, _process) = Probe::boot(&home, "before_replay");
        probe.event("before_replay");
        let path = home.path.join("hall.sock");
        let mut peers: Vec<_> = (1..=CLIENTS)
            .map(|n| {
                // On a busy Mac this loop can be faster than the process that accepts.
                let mut socket = UnixStream::connect(&path);
                support::wait_until(|| {
                    if socket.is_err() {
                        socket = UnixStream::connect(&path);
                    }
                    socket.is_ok()
                });
                let socket =
                    socket.unwrap_or_else(|error| panic!("Client {n} of {CLIENTS}: {error}"));
                socket
                    .set_read_timeout(Some(Duration::from_secs(4)))
                    .unwrap_or_else(|error| panic!("{error}"));
                Peer(BufReader::new(socket))
            })
            .collect();
        for peer in &mut peers {
            let socket = peer.0.get_mut();
            socket
                .set_nonblocking(true)
                .unwrap_or_else(|error| panic!("{error}"));
            let early = socket.read(&mut [0]).map_err(|error| error.kind());
            assert_eq!(early, Err(ErrorKind::WouldBlock));
            socket
                .set_nonblocking(false)
                .unwrap_or_else(|error| panic!("{error}"));
        }
        probe.release(b'c');
        for peer in &mut peers {
            assert_eq!(peer.receive()["protocol"], PROTOCOL);
        }
        let last = &mut peers[CLIENTS - 1];
        last.send(json!({"protocol":PROTOCOL}));
        last.ok(json!({"op":"serve"}));
    }

    #[test]
    fn a_client_gets_no_greeting_when_the_replay_fails() {
        let home = Home::new();
        let (probe, mut process) = Probe::boot(&home, "before_replay");
        probe.event("before_replay");
        let mut peer = Peer::raw(&home);
        probe.release(b'x');
        assert!(!process.wait().success());
        let mut line = String::new();
        // The end of the process closes the socket or resets it.
        drop(peer.0.read_line(&mut line));
        assert_eq!(line, "");
    }

    #[test]
    fn accept_resumes_after_a_full_file_table() {
        let home = Home::new();
        let (probe, _process) = Probe::start(&home, "file_table");
        let event = probe.event_where("accept resumed", |event| {
            event.starts_with(b"accept resumed ")
        });
        let micros = support::text(&event)
            .trim_start_matches("accept resumed ")
            .parse::<u128>()
            .unwrap_or_else(|error| panic!("{error}"));
        assert!(
            micros >= 9_000,
            "The accept pause was only {micros} microseconds."
        );
        Peer::new(&home).ok(json!({"op":"serve"}));
    }

    #[test]
    fn order_wakes_do_not_recur_after_the_seat_has_no_action_due() {
        let home = Home::new();
        let (probe, _process) = Probe::start(&home, "short_wait");
        let mut peer = Peer::new(&home);
        let data = peer.ok(json!({"op":"open","id":"order-wakes","format":"decision","question":"Which room?","options":["East room","West room"],"seats":8,"width":1}))["data"].clone();
        let talk = talk_value(&data);
        let a = seat(&data, 0);
        let order = |peer: &mut Peer, id: &str, text: &str, from: Option<&str>| {
            assert_eq!(
                peer.call(
                    "terminal",
                    json!({"op":"order","talk":talk,"id":id,"text":text,"from":from})
                )["exit"],
                0
            );
        };
        let parked = |word: &str| {
            let answer = park(&home, &probe, word).receive();
            assert_eq!(answer["text"], nothing_yet(word));
        };
        order(&mut peer, "o1", "Check the floor plan.", None);
        let wake = park(&home, &probe, a).receive();
        assert!(
            wake["text"]
                .as_str()
                .is_some_and(|text| text.contains("ORDER 1")),
            "{wake}"
        );
        peer.ok(json!({"op":"say","code":wake["data"]["code"],"head":["fact"],"body":"The east room has a window. Source: floor plan."}));
        parked(a);
        save(
            &mut peer,
            seat(&data, 1),
            "fact",
            "The west room has a larger table. Source: floor plan.",
        );
        for n in 2..8 {
            save(&mut peer, seat(&data, n), "pass", "");
        }
        for n in 0..8 {
            save(&mut peer, seat(&data, n), "pass", "");
        }
        let vote = |peer: &mut Peer, n: usize| {
            let card = peer.ok(json!({"op":"next","word":seat(&data,n)}));
            peer.ok(json!({"op":"say","code":card["data"]["code"],"head":["score","A=8","B=3"],"body":"The light is useful."}));
        };
        vote(&mut peer, 0);
        order(&mut peer, "o2", "Prefer a quiet room.", None);
        let wake = park(&home, &probe, a).receive();
        assert!(
            wake["text"]
                .as_str()
                .is_some_and(|text| text.contains("ORDER 2")),
            "{wake}"
        );
        peer.ok(json!({"op":"say","code":wake["data"]["code"],"head":["score","A=8","B=3"],"body":"The light is useful."}));
        parked(a);
        for n in 1..8 {
            vote(&mut peer, n);
        }
        order(&mut peer, "o3", "Check the cost again.", Some("objections"));
        let due = peer.ok(json!({"op":"due","talk":talk,"json":true}));
        let due_seats = due["data"]["seats"]
            .as_array()
            .unwrap_or_else(|| panic!("No due seats: {due}"));
        let outside = (1..=8)
            .find(|id| !due_seats.contains(&json!(id)))
            .unwrap_or_else(|| panic!("All seats discuss: {due}"));
        let outside = seat(&data, outside - 1);
        let wake = park(&home, &probe, outside).receive();
        assert!(
            wake["text"]
                .as_str()
                .is_some_and(|text| text.contains("ORDER 3")),
            "{wake}"
        );
        parked(outside);
    }

    fn talk_value(data: &Value) -> &str {
        data["talk"]
            .as_str()
            .unwrap_or_else(|| panic!("Missing talk"))
    }

    fn save(peer: &mut Peer, word: &str, kind: &str, body: &str) {
        let card = peer.ok(json!({"op":"next","word":word}));
        peer.ok(json!({"op":"say","code":card["data"]["code"],"head":[kind],"body":body}));
    }

    fn park(home: &Home, probe: &Probe, word: &str) -> Peer {
        let mut peer = Peer::new(home);
        peer.send(json!({"door":"agent","call":{"op":"next","word":word,"wait":true}}));
        probe.event("parked");
        peer
    }

    #[test]
    fn a_wait_wakes_on_a_step_order_and_end() {
        let home = Home::new();
        let (probe, _process) = Probe::start(&home, "");
        let mut peer = Peer::new(&home);
        let data = open(&mut peer, false, "waits-one");
        let talk = talk_value(&data);
        let [a, b, c] = [seat(&data, 0), seat(&data, 1), seat(&data, 2)];
        save(
            &mut peer,
            a,
            "fact",
            "The east room has a window. Source: floor plan.",
        );
        let mut waiting = park(&home, &probe, a);
        save(
            &mut peer,
            b,
            "fact",
            "The west room has a larger table. Source: floor plan.",
        );
        save(&mut peer, c, "pass", "");
        let next = waiting.receive();
        assert_eq!(next["exit"], 0);
        assert!(
            next["text"]
                .as_str()
                .is_some_and(|text| text.contains("Propose one way")),
            "{next}"
        );
        save(&mut peer, a, "pass", "");
        let mut waiting = park(&home, &probe, a);
        assert_eq!(
            peer.call(
                "terminal",
                json!({"op":"order","talk":talk,"id":"order-one","text":"Use the quiet room."})
            )["exit"],
            0
        );
        let next = waiting.receive();
        assert_eq!(next["exit"], 0);
        assert!(
            next["text"]
                .as_str()
                .is_some_and(|text| text.contains("ORDER 1")),
            "{next}"
        );
        let mut waiting = park(&home, &probe, a);
        let mut watch = Peer::new(&home);
        watch.send(json!({"door":"agent","call":{"op":"watch","talk":talk,"follow":true}}));
        assert_eq!(watch.receive()["more"], true);
        assert_eq!(
            peer.call("terminal", json!({"op":"stop","talk":talk,"id":"stop-one"}))["exit"],
            0
        );
        assert!(
            waiting.receive()["text"]
                .as_str()
                .is_some_and(|text| text.contains("STOPPED"))
        );
        assert_eq!(
            peer.call("agent", json!({"op":"verify","talk":talk}))["exit"],
            0
        );

        let end = watch.receive();
        assert_eq!(end["exit"], 0, "{end}");
        assert_ne!(end["more"], true);
        assert!(
            end["text"]
                .as_str()
                .is_some_and(|text| text.contains("STOPPED"))
        );
    }

    #[test]
    fn a_new_wait_replaces_the_old_and_a_client_can_leave() {
        let home = Home::new();
        let (probe, _process) = Probe::start(&home, "");
        let mut peer = Peer::new(&home);
        let data = open(&mut peer, false, "waits-one");
        let a = seat(&data, 0);
        save(&mut peer, a, "pass", "");
        let mut first = park(&home, &probe, a);
        let mut second = park(&home, &probe, a);
        assert_eq!(
            first.receive()["text"],
            "A newer wait took this seat. You can stop here."
        );
        probe.event("left");
        let talk = talk_value(&data);
        let order = peer.call(
            "terminal",
            json!({"op":"order","talk":talk,"id":"wait-order","text":"Use the quiet room."}),
        );
        assert_eq!(order["exit"], 0, "{order}");
        let card = second.receive();
        assert_eq!(card["exit"], 0, "{card}");
        assert!(
            card["text"]
                .as_str()
                .is_some_and(|text| text.contains("ORDER 1")),
            "{card}"
        );
        probe.event("left");
        let third = park(&home, &probe, a);
        drop(third);
        probe.event("left");
        peer.ok(json!({"op":"due","talk":talk}));
    }

    #[test]
    fn an_idle_peer_closes_after_the_hello() {
        let home = Home::new();
        let (_, _process) = Probe::start(&home, "short_idle");
        let mut peer = Peer::new(&home);
        assert!(
            peer.0
                .fill_buf()
                .unwrap_or_else(|error| panic!("{error}"))
                .is_empty(),
            "Expected the idle connection to close."
        );
    }

    #[test]
    fn a_due_wait_returns_and_a_timeout_saves_no_view() {
        let home = Home::new();
        let (probe, _process) = Probe::start(&home, "short_wait");
        let mut peer = Peer::new(&home);
        let data = open(&mut peer, false, "waits-one");
        let word = seat(&data, 0);
        let card = park(&home, &probe, word).receive();
        assert!(card["data"]["code"].is_string(), "{card}");
        peer.ok(json!({"op":"say","code":card["data"]["code"],"head":["pass"],"body":""}));
        let db = rusqlite::Connection::open_with_flags(
            home.path.join("hall.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap_or_else(|error| panic!("{error}"));
        let shown = || {
            db.query_row(
                "SELECT count(*) FROM entry WHERE act = 'shown'",
                [],
                |row| row.get::<_, u32>(0),
            )
            .unwrap_or_else(|error| panic!("{error}"))
        };
        assert_eq!(shown(), 1);
        let timeout = park(&home, &probe, word).receive();
        assert_eq!(timeout["text"], nothing_yet(word));
        assert_eq!(shown(), 1);
    }

    #[test]

    fn stop_drains_the_writer_queue_and_answers_saved_calls() {
        let home = Home::new();
        let (probe, mut process) = Probe::start(&home, "before_commit");
        let mut a = Peer::new(&home);
        let mut b = Peer::new(&home);
        let mut stop = Peer::new(&home);
        a.send(json!({"door":"agent","call":{"op":"open","id":"open-one","format":"decision","question":"Where shall we meet?","seats":3,"width":1}}));
        probe.event("before_commit");
        probe.event("queued");

        b.send(json!({"door":"agent","call":{"op":"open","id":"open-two","format":"decision","question":"What shall we eat?","seats":3,"width":1}}));
        probe.event("queued");
        stop.send(json!({"door":"terminal","call":{"op":"serve_stop"}}));
        probe.event("draining");
        probe.release(b'c');
        assert_eq!(a.receive()["exit"], 0);
        probe.event("before_commit");
        probe.release(b'c');
        assert_eq!(b.receive()["exit"], 0);
        assert_eq!(stop.receive()["exit"], 0);
        assert!(process.wait().success());
    }

    #[test]
    fn a_writer_error_ends_a_wait_and_the_process() {
        let home = Home::new();
        let (probe, mut process) = Probe::start(&home, "before_commit");
        let mut author = Peer::new(&home);
        author.send(json!({"door":"agent","call":{"op":"open","id":"open-one","format":"decision","question":"Where shall we meet?","seats":3,"width":1}}));
        probe.event("before_commit");
        probe.release(b'c');
        let data = author.receive()["data"].clone();
        let word = seat(&data, 0);
        author.send(json!({"door":"agent","call":{"op":"next","word":word}}));
        probe.event("before_commit");
        probe.release(b'c');
        let card = author.receive();
        author.send(json!({"door":"agent","call":{"op":"say","code":card["data"]["code"],"head":["pass"],"body":""}}));
        probe.event("before_commit");
        probe.release(b'c');
        assert_eq!(author.receive()["exit"], 0);
        let mut waiting = park(&home, &probe, word);
        author.send(json!({"door":"agent","call":{"op":"open","id":"open-two","format":"decision","question":"What shall we eat?","seats":3,"width":1}}));
        probe.event("before_commit");
        let db = home.path.join("hall.db");
        std::fs::rename(&db, home.path.join("backup")).unwrap_or_else(|error| panic!("{error}"));
        std::fs::create_dir(&db).unwrap_or_else(|error| panic!("{error}"));
        probe.release(b'f');
        assert_eq!(waiting.receive()["exit"], 5);
        assert_eq!(author.receive()["exit"], 5);
        assert!(!process.wait().success());
        let log = std::fs::read_to_string(home.path.join("serve.log"))
            .unwrap_or_else(|error| panic!("{error}"));
        assert!(log.contains("The writer could not"));
        assert!(!log.contains("What shall we eat?"));
    }
}

#[test]
fn the_first_line_has_a_deadline() {
    let home = Home::new();
    let _process = home.serve();
    let mut peer = Peer::raw(&home);
    assert_eq!(peer.receive()["protocol"], PROTOCOL);
    let mut line = String::new();
    assert_eq!(
        peer.0
            .read_line(&mut line)
            .unwrap_or_else(|error| panic!("{error}")),
        0
    );
    Peer::new(&home).ok(json!({"op":"serve"}));
}

#[test]
fn greeting_and_request_lines_stop_at_one_mib() {
    let home = Home::new();
    let _process = home.serve();
    let send = |peer: &mut Peer, json: &str, extra| {
        let mut line = vec![b' '; 1_048_576 - json.len() + extra];
        line.extend(json.as_bytes());
        line.push(b'\n');
        peer.0
            .get_mut()
            .write_all(&line)
            .unwrap_or_else(|error| panic!("{error}"));
    };
    for extra in [0, 1] {
        for hello in [false, true] {
            let mut peer = if hello {
                Peer::raw(&home)
            } else {
                Peer::new(&home)
            };
            if hello {
                assert_eq!(peer.receive()["protocol"], PROTOCOL);
                send(&mut peer, &format!(r#"{{"protocol":{PROTOCOL}}}"#), extra);
            } else {
                send(
                    &mut peer,
                    r#"{"door":"agent","call":{"op":"serve"}}"#,
                    extra,
                );
            }
            if extra == 0 {
                if hello {
                    peer.ok(json!({"op":"serve"}));
                } else {
                    assert_eq!(peer.receive()["exit"], 0);
                }
            } else {
                let answer = peer.receive();
                assert_eq!(answer["exit"], 2);
                assert_eq!(answer["text"], "Request line too long. Run hall watch.");
            }
        }
    }
}

#[test]
fn a_large_why_arrives_whole_and_slow_peers_leave_room_for_a_write() {
    use std::net::Shutdown;
    use std::time::Instant;

    let home = Home::new();
    let mut process = home.serve();
    let mut setup = Peer::new(&home);
    let talk = large_why::ended(&mut setup, "main-history", 610);
    let second = large_why::ended(&mut setup, "second-history", 220);
    process.kill();
    let _process = home.serve();

    let answer = home.run(&["why", &talk]);
    assert!(
        answer.status.success(),
        "The CLI did not get the full answer."
    );
    let text = support::text(&answer.stdout);
    assert!(
        (3_600_000..3_700_000).contains(&text.len()),
        "{} bytes",
        text.len()
    );
    assert_eq!(text.matches("Note ").count(), 610);
    assert!(text.contains("Note 609:"));
    assert!(text.ends_with(&format!("Run hall result {talk}.\n")));

    let mut writer = Peer::new(&home);
    let other = open(&mut writer, false, "beside-history");
    for _ in 0..8 {
        let answer = writer.call("agent", json!({"op":"why", "talk":"tmissing"}));
        assert_eq!(answer["exit"], 2);
        assert_eq!(answer["text"], "The request is not valid. Run hall watch.");
    }
    let mut first = large_why::waiting(&home, &talk, 8);
    for peer in &mut first {
        peer.wait_for_answer();
    }
    let mut small = Peer::new(&home);
    small.send(json!({"door":"agent", "call":{"op":"why", "talk":other["talk"]}}));
    small
        .0
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(
        matches!(small.0.fill_buf(), Err(error) if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
    );
    drop(small);

    let mut waiting = large_why::waiting(&home, &second, 12);
    let start = Instant::now();
    let saved = writer.call(
        "terminal",
        json!({
            "op":"order", "id":"beside-order", "talk":other["talk"], "text":"Check the window." ,
        }),
    );
    assert_eq!(saved["exit"], 0);
    assert!(
        start.elapsed() < Duration::from_millis(300),
        "{:?}",
        start.elapsed()
    );

    drop(waiting.pop());
    for peer in &waiting {
        peer.0
            .get_ref()
            .set_nonblocking(true)
            .unwrap_or_else(|error| panic!("{error}"));
    }
    let mut ready = || {
        waiting
            .iter_mut()
            .map(|peer| {
                peer.0
                    .fill_buf()
                    .is_ok_and(|bytes| bytes.starts_with(b"{\"exit\":0,"))
            })
            .filter(|&has_answer| has_answer)
            .count()
    };
    let closed = first.swap_remove(0);
    closed
        .0
        .get_ref()
        .shutdown(Shutdown::Both)
        .unwrap_or_else(|error| panic!("{error}"));
    drop(closed);
    assert!(support::wait_within(Duration::from_secs(2), || ready() >= 1));
    drop(first);
    assert!(support::wait_within(Duration::from_secs(1), || ready() >= 2));
}

#[cfg(not(debug_assertions))]
#[test]
fn a_release_process_has_no_test_switches() {
    use std::os::unix::net::UnixDatagram;

    for hold in ["before_commit", "before_socket_close"] {
        let home = Home::new();
        let events = home.path.with_file_name("events.sock");
        let sink = UnixDatagram::bind(&events).unwrap();
        sink.set_nonblocking(true).unwrap();
        let mut process = support::Process(
            home.command(&["serve", "--detached"])
                .env("HALL_TEST_EVENTS", events)
                .env("HALL_TEST_HOLD", hold)
                .env("HALL_TEST_HALL_IDLE_MS", "50")
                .spawn()
                .unwrap_or_else(|error| panic!("{error}")),
        );
        let greeting = home
            .greeting()
            .or_else(|| {
                assert!(home.wait_for_answer());
                home.greeting()
            })
            .unwrap();
        let greeting: Value = serde_json::from_str(&greeting).unwrap();
        assert_eq!(greeting["protocol"], 3);
        assert_eq!(greeting["version"], env!("CARGO_PKG_VERSION"));
        assert!(!support::wait_within(Duration::from_millis(300), || {
            process.0.try_wait().unwrap().is_some()
        }));
        let mut peer = Peer::new(&home);
        open(&mut peer, false, "release-open");
        assert_eq!(peer.call("terminal", json!({"op":"serve_stop"}))["exit"], 0);
        assert!(process.wait().success());
        assert_eq!(
            sink.recv(&mut [0; 64]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

#[test]
fn text_checks_precede_seat_and_control_checks() {
    let home = Home::new();
    let _process = home.serve();
    let mut peer = Peer::new(&home);
    let data = open(&mut peer, false, "open-one");
    let word = seat(&data, 0);
    let calls = [
        (
            "family",
            json!({"op":"join","word":"unknown","family":word}),
        ),
        (
            "order",
            json!({"op":"order","talk":data["talk"],"id":"order-one","text":word}),
        ),
        (
            "answer",
            json!({"op":"say","code":"wrong","head":["fact"],"body":word}),
        ),
    ];
    for (field, call) in calls {
        let answer = peer.call("agent", call);
        let shown = answer.to_string().contains(word);
        assert!(!shown, "The {field} refusal shows a word.");
        assert_eq!(answer["exit"], 2, "{answer}");
        assert_eq!(
            answer["text"],
            format!(
                "Not saved: {field} contains a seat or lead word. Remove it and send the request again."
            )
        );
    }
}

#[test]
fn only_a_terminal_can_stop_a_process_with_a_different_protocol() {
    let home = Home::new();
    let mut process = home.serve();
    for (door, exit) in [("agent", 5), ("terminal", 0)] {
        let mut peer = Peer::raw(&home);
        assert_eq!(peer.receive()["protocol"], PROTOCOL);
        peer.send(json!({"protocol":73,"stop":{"door":door}}));
        assert_eq!(peer.receive()["exit"], exit);
    }
    assert!(process.wait().success());
}

#[test]
fn a_missing_or_unknown_door_is_refused() {
    let home = Home::new();
    let _process = home.serve();
    let mut peer = Peer::new(&home);
    let mut exits = Vec::new();

    for request in [
        json!({"call":{"op":"serve"}}),
        json!({"door":"other","call":{"op":"serve"}}),
    ] {
        peer.send(request);
        exits.push(peer.receive()["exit"].clone());
    }
    assert_eq!(exits, [json!(2), json!(2)]);
    peer.ok(json!({"op":"serve"}));
}

#[test]
fn each_of_fifty_seats_can_get_the_end_state_at_once() {
    let home = Home::new();
    let _process = home.serve();
    let mut peer = Peer::new(&home);
    let data = peer
        .ok(json!({"op":"open","id":"large","format":"decision","question":"Which room?","seats":50,"width":1}))["data"]
        .clone();
    assert_eq!(
        peer.call(
            "terminal",
            json!({"op":"stop","talk":data["talk"],"id":"stop"})
        )["exit"],
        0
    );
    let mut peers: Vec<_> = (0..50).map(|_| Peer::new(&home)).collect();
    for (n, peer) in peers.iter_mut().enumerate() {
        peer.send(json!({"door":"agent","call":{"op":"next","word":seat(&data,n),"wait":true}}));
    }
    for mut peer in peers {
        let answer = peer.receive();
        assert_eq!(answer["exit"], 0, "{answer}");
        assert!(
            answer["text"]
                .as_str()
                .is_some_and(|text| text.contains("STOPPED")),
            "{answer}"
        );
    }
}

#[test]
fn verify_names_damaged_talks_and_counts_the_rest() {
    let home = Home::new();
    let _process = home.serve();
    let mut peer = Peer::new(&home);
    let data = open(&mut peer, false, "open-one");
    let id = data["talk"]
        .as_str()
        .unwrap_or_else(|| panic!("No talk ID"));
    let db = rusqlite::Connection::open(home.path.join("hall.db"))
        .unwrap_or_else(|error| panic!("{error}"));
    db.execute(
        "UPDATE entry SET at = at + 1 WHERE talk = ?1 AND n = 1",
        [id],
    )
    .unwrap_or_else(|error| panic!("{error}"));
    let long = "-".repeat(180);
    db.execute("INSERT INTO talk SELECT ?1,format_sum,rules,key,ended,tail_n,tail_sum FROM talk WHERE id=?2", (&long,id)).unwrap_or_else(|error| panic!("{error}"));
    for n in 0..25 {
        db.execute("INSERT INTO talk SELECT ?1,format_sum,rules,key,ended,tail_n,tail_sum FROM talk WHERE id=?2", (format!("{n:02}\nname"),id)).unwrap_or_else(|error| panic!("{error}"));
    }
    let one = peer.call("agent", json!({"op":"verify","talk":id}));
    assert_eq!(one["exit"], 1);
    assert!(
        one["text"]
            .as_str()
            .is_some_and(|text| text.lines().any(|line| line.contains(id)))
    );
    let all = peer.call("agent", json!({"op":"verify"}));
    assert_eq!(all["exit"], 1);
    let text = all["text"].as_str().unwrap_or_else(|| panic!("No text"));
    assert!(text.contains(r"00\u{a}name"), "{text}");
    assert!(
        text.lines()
            .any(|line| line == format!("{}...: damaged.", "-".repeat(160)))
    );
    assert!(text.contains("7 more damaged talks"), "{text}");
}

#[test]
fn due_checks_the_whole_lead_word_of_the_named_talk() {
    let home = Home::new();
    let _process = home.serve();
    let mut peer = Peer::new(&home);
    let data = open(&mut peer, false, "first");
    let other = open(&mut peer, true, "second");
    let lead = data["lead"]
        .as_str()
        .unwrap_or_else(|| panic!("No lead word"));
    let mut wrong = lead.to_owned();
    let last = wrong.pop().unwrap_or_else(|| panic!("Empty lead word"));
    wrong.push(if last == '0' { '1' } else { '0' });
    let attempts = [json!(wrong), other["lead"].clone()];
    let exits = attempts.map(|lead| {
        let answer = peer.call(
            "agent",
            json!({"op":"due","talk":data["talk"],"words":true,"lead":lead}),
        );
        assert!(
            !answer
                .to_string()
                .contains(lead.as_str().unwrap_or_else(|| panic!("No lead word")))
        );
        answer["exit"].clone()
    });
    assert_eq!(exits, [json!(2), json!(2)]);
    let answer = peer.ok(json!({"op":"due","talk":data["talk"],"words":true,"lead":lead}));
    assert!(
        answer["text"]
            .as_str()
            .is_some_and(|text| text.contains(seat(&data, 0)))
    );
}
