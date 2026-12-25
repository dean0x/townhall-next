//! The process serves real clients over its private socket.

mod support;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use serde_json::{Value, json};
use support::Home;

struct Peer(BufReader<UnixStream>);

impl Peer {
    fn raw(home: &Home) -> Self {
        let socket = UnixStream::connect(home.path.join("hall.sock"))
            .unwrap_or_else(|error| panic!("{error:?}"));
        socket
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap_or_else(|error| panic!("{error:?}"));
        socket
            .set_write_timeout(Some(Duration::from_secs(4)))
            .unwrap_or_else(|error| panic!("{error:?}"));
        Self(BufReader::new(socket))
    }

    fn new(home: &Home) -> Self {
        let mut peer = Self::raw(home);
        assert_eq!(peer.receive()["protocol"], 1);
        peer.send(json!({"protocol":1}));
        peer
    }

    fn send(&mut self, value: Value) {
        writeln!(self.0.get_mut(), "{value}").unwrap_or_else(|error| panic!("{error:?}"));
    }

    fn receive(&mut self) -> Value {
        let mut line = String::new();
        assert_ne!(
            self.0
                .read_line(&mut line)
                .unwrap_or_else(|error| panic!("{error:?}")),
            0,
            "The peer closed."
        );
        serde_json::from_str(&line).unwrap_or_else(|error| panic!("{error}: {line}"))
    }

    fn call(&mut self, door: &str, call: Value) -> Value {
        self.send(json!({"door":door,"call":call}));
        self.receive()
    }

    fn ok(&mut self, call: Value) -> Value {
        let answer = self.call("agent", call);
        assert_eq!(answer["exit"], 0, "{answer}");
        answer
    }
}

fn open(peer: &mut Peer, again: bool, id: &str) -> Value {
    peer.ok(
        json!({"op":"open","id":id,"again":again,"question":"Where shall we put the meeting room?",
        "options":["Use the east room", "Use the west room"],"seats":3,"width":1}),
    )["data"]
        .clone()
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
    let mut old = Peer::raw(&home);
    assert_eq!(old.receive()["protocol"], 1);
    old.send(json!({"protocol":2}));
    let answer = old.receive();
    assert_eq!(answer["exit"], 5);
    assert_eq!(
        answer["text"],
        "The hall uses a different protocol. Run hall serve --stop. Then run the same command again."
    );
    Peer::new(&home).ok(json!({"op":"serve"}));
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
    use std::cell::RefCell;
    use std::os::unix::net::UnixDatagram;
    use std::path::PathBuf;
    use support::Process;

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

    #[test]
    fn the_stop_hello_works_at_the_reserve() {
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
        let mut reserved = Peer::new(&home);
        assert_eq!(reserved.call("agent", json!({"op":"serve"}))["exit"], 5);
        let mut stop = Peer::raw(&home);
        assert_eq!(stop.receive()["protocol"], 1);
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
        peer.send(json!({"protocol":1}));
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
        assert_eq!(peer.receive()["protocol"], 1);
        assert_eq!(peer.receive()["exit"], 0);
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
        let data = peer.ok(json!({"op":"open","id":"order-wakes","question":"Which room?","options":["East room","West room"],"seats":8,"width":1}))["data"].clone();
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
            assert_eq!(
                answer["text"],
                format!("Nothing yet. Run hall next {word} --wait.")
            );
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
        order(&mut peer, "o3", "Check the cost again.", Some("object"));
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
        let second = park(&home, &probe, a);
        assert_eq!(
            first.receive()["text"],
            "A newer wait took this seat. You can stop here."
        );
        probe.event("left");
        drop(second);
        probe.event("left");
        peer.ok(json!({"op":"due","talk":talk_value(&data)}));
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
        assert_eq!(
            timeout["text"],
            format!("Nothing yet. Run hall next {word} --wait.")
        );
        assert_eq!(shown(), 1);
    }

    #[test]

    fn stop_drains_the_writer_queue_and_answers_saved_calls() {
        let home = Home::new();
        let (probe, mut process) = Probe::start(&home, "before_commit");
        let mut a = Peer::new(&home);
        let mut b = Peer::new(&home);
        let mut stop = Peer::new(&home);
        a.send(json!({"door":"agent","call":{"op":"open","id":"open-one","question":"Where shall we meet?","seats":3,"width":1}}));
        probe.event("before_commit");
        probe.event("queued");

        b.send(json!({"door":"agent","call":{"op":"open","id":"open-two","question":"What shall we eat?","seats":3,"width":1}}));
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
        author.send(json!({"door":"agent","call":{"op":"open","id":"open-one","question":"Where shall we meet?","seats":3,"width":1}}));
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
        author.send(json!({"door":"agent","call":{"op":"open","id":"open-two","question":"What shall we eat?","seats":3,"width":1}}));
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
    assert_eq!(peer.receive()["protocol"], 1);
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
fn a_full_length_line_ends_at_the_newline() {
    let home = Home::new();
    let _process = home.serve();
    let mut peer = Peer::new(&home);
    let request = r#"{"door":"agent","call":{"op":"serve"}}"#;
    let mut line = vec![b' '; 1_048_576 - request.len()];
    line.extend(request.as_bytes());
    line.push(b'\n');
    peer.0
        .get_mut()
        .write_all(&line)
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(peer.receive()["exit"], 0);
}

#[cfg(not(debug_assertions))]
#[test]
fn a_release_process_has_no_test_switches() {
    let home = Home::new();
    let mut process = support::Process(
        home.command(&["serve", "--detached"])
            .env("HALL_TEST_EVENTS", home.path.join("missing"))
            .env("HALL_TEST_HOLD", "before_commit")
            .spawn()
            .unwrap_or_else(|error| panic!("{error}")),
    );
    assert!(home.wait_for_answer());
    let mut peer = Peer::new(&home);
    open(&mut peer, false, "release-open");
    assert_eq!(peer.call("terminal", json!({"op":"serve_stop"}))["exit"], 0);
    assert!(process.wait().success());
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
        assert_eq!(answer["exit"], 2, "{answer}");
        assert_eq!(
            answer["text"],
            format!(
                "Not saved: {field} contains a seat or lead word. Remove it and send the request again."
            )
        );
        assert!(!answer.to_string().contains(word));
    }
}

#[test]
fn only_a_terminal_can_stop_a_process_with_a_different_protocol() {
    let home = Home::new();
    let mut process = home.serve();
    for (door, exit) in [("agent", 5), ("terminal", 0)] {
        let mut peer = Peer::raw(&home);
        assert_eq!(peer.receive()["protocol"], 1);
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
        .ok(json!({"op":"open","id":"large","question":"Which room?","seats":50,"width":1}))["data"]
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
