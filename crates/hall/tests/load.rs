//! Measure complete replies and compare them with a copy of the store.
mod support;

use std::fs;
use std::io::Write;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hall_core::engine::{Env, Input, Open, Reply, Say, decide};
use hall_core::entry::{Door, RequestId, TalkId};
use hall_core::format::Format;
use hall_core::talk::{MAIN, Talk};
use hall_core::text::AnswerInput;
use rusqlite::Connection;
use rustix::process::{Resource, getrlimit, setrlimit};
use serde_json::{Value, json};
use support::{Home, PROTOCOL, Process};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::Barrier;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

const LIMIT: Duration = Duration::from_secs(300);
const BODY: &str = "fact\nThe meter has one reading.";

fn must<T, E: std::fmt::Display>(result: Result<T, E>) -> T {
    result.unwrap_or_else(|error| panic!("{error}"))
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_else(|| panic!("Expected text."))
}

struct Peer(BufReader<UnixStream>);

impl Peer {
    async fn connect(home: &Home) -> Self {
        let socket = must(UnixStream::connect(home.path.join("hall.sock")).await);
        let mut peer = Self(BufReader::new(socket));
        assert_eq!(peer.receive().await["protocol"], PROTOCOL);
        peer.send(json!({"protocol":PROTOCOL})).await;
        peer
    }

    async fn send(&mut self, request: Value) {
        let mut bytes = must(serde_json::to_vec(&request));
        bytes.push(b'\n');
        must(self.0.get_mut().write_all(&bytes).await);
    }

    async fn receive(&mut self) -> Value {
        let mut line = String::new();
        let mut cap = (&mut self.0).take(1_048_577);
        assert!(must(cap.read_line(&mut line).await) < 1_048_577);
        must(serde_json::from_str(&line))
    }

    async fn call(&mut self, call: Value) -> Value {
        self.send(request(call)).await;
        let response = self.receive().await;
        assert_eq!(response["exit"], 0, "{response}");
        response
    }
}

fn request(call: Value) -> Value {
    json!({"door":"agent", "call":call})
}

fn next(word: &str, wait: bool) -> Value {
    json!({"op":"next", "word":word, "wait":wait})
}

fn say(code: &str) -> Value {
    json!({"op":"say", "code":code, "head":["fact"], "body":"The meter has one reading."})
}

struct Seat {
    word: String,
    code: String,
}

struct Table {
    talk: String,
    lead: String,
    seats: Vec<Seat>,
}

async fn setup(home: &Home, count: usize, seats: usize, prefix: &str) -> Vec<Table> {
    let mut peer = Peer::connect(home).await;
    let mut tables = Vec::with_capacity(count);
    // Twelve options let all seats vote as soon as the facts close.
    let options: Vec<_> = (1..=12).map(|n| format!("Use room {n}.")).collect();
    for i in 0..count {
        let opened = peer.call(json!({
            "op":"open", "id":format!("{prefix}-{i}"),"format":"decision", "question":format!("Which {prefix} room {i}?"),
            "options":options, "seats":seats, "width":5,
        })).await;
        let data = &opened["data"];
        let mut table = Table {
            talk: string(&data["talk"]).to_owned(),
            lead: string(&data["lead"]).to_owned(),
            seats: Vec::with_capacity(seats),
        };
        let roster = data["seats"]
            .as_array()
            .unwrap_or_else(|| panic!("No roster."));
        assert_eq!(roster.len(), seats);
        for seat in roster {
            let word = string(&seat["word"]);
            let card = peer.call(next(word, false)).await;
            table.seats.push(Seat {
                word: word.to_owned(),
                code: string(&card["data"]["code"]).to_owned(),
            });
        }
        tables.push(table);
    }
    tables
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Kind {
    Write,
    Next,
    Wait,
    Stop,
    DuringStop,
}

enum Task {
    Call(Peer, Kind, Value),
    Wait(Peer, bool),
    Serial(Peer, Vec<Value>),
}

impl Task {
    async fn run(self, start: Instant) -> Vec<(Kind, Duration)> {
        match self {
            Self::Call(mut peer, kind, call) => {
                let answer = peer.call(call).await;
                let elapsed = start.elapsed();
                if kind == Kind::Write {
                    must(saved(&answer));
                }
                vec![(kind, elapsed)]
            }
            Self::Wait(mut peer, ended) => {
                let answer = peer.receive().await;
                let elapsed = start.elapsed();
                assert_eq!(answer["exit"], 0, "{answer}");
                if ended {
                    assert!(
                        string(&answer["text"]).contains("This talk ended: STOPPED."),
                        "{answer}"
                    );
                } else {
                    assert!(answer["data"]["code"].is_string(), "{answer}");
                }
                vec![(Kind::Wait, elapsed)]
            }
            Self::Serial(mut peer, calls) => {
                let mut times = Vec::with_capacity(calls.len());
                for call in calls {
                    let sent = Instant::now();
                    must(saved(&peer.call(call).await));
                    times.push((Kind::DuringStop, sent.elapsed()));
                }
                times
            }
        }
    }
}

async fn measure(tasks: Vec<Task>) -> Vec<(Kind, Duration)> {
    let barrier = Arc::new(Barrier::new(tasks.len() + 1));
    let start = Arc::new(std::sync::OnceLock::new());
    let mut joining = JoinSet::new();
    let count = tasks.len();
    for task in tasks {
        let barrier = barrier.clone();
        let start = start.clone();
        joining.spawn(async move {
            barrier.wait().await;
            barrier.wait().await;
            task.run(*start.get().unwrap_or_else(|| panic!("No start signal.")))
                .await
        });
    }
    barrier.wait().await;
    assert!(start.set(Instant::now()).is_ok());
    barrier.wait().await;
    let mut times = Vec::new();
    for _ in 0..count {
        times.extend(must(
            joining
                .join_next()
                .await
                .unwrap_or_else(|| panic!("No task result.")),
        ));
    }
    times
}

fn saved(reply: &Value) -> Result<(), &'static str> {
    if reply["exit"] == 0
        && reply["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("Saved as e"))
    {
        Ok(())
    } else {
        Err("An answer was not saved.")
    }
}

type ActKey = (String, i64);

fn keys(tables: &[Table]) -> Vec<ActKey> {
    tables
        .iter()
        .flat_map(|table| {
            (1..=table.seats.len()).map(|n| (table.talk.clone(), must(i64::try_from(n))))
        })
        .collect()
}

fn copy_store(home: &Home) -> (Connection, tempfile::TempDir) {
    let dir = must(tempfile::tempdir());
    for name in ["hall.db", "hall.db-wal"] {
        let source = home.path.join(name);
        if name == "hall.db" || source.exists() {
            must(fs::copy(source, dir.path().join(name)));
        }
    }
    (must(Connection::open(dir.path().join("hall.db"))), dir)
}

fn check_rows(db: &Connection, mut expected: Vec<ActKey>) -> Result<(), &'static str> {
    let mut query = must(db.prepare("SELECT talk, seat FROM entry WHERE act='say' AND kind='fact' AND late=0 ORDER BY talk, seat"));
    let rows = must(query.query_map([], |row| Ok((row.get(0)?, row.get(1)?))));
    expected.sort_unstable();
    if must(rows.collect::<Result<Vec<ActKey>, _>>()) == expected {
        Ok(())
    } else {
        Err("The act rows do not match the completed writes.")
    }
}

fn times(samples: &[(Kind, Duration)], kind: Kind, n: usize, report: bool) -> Duration {
    let mut group: Vec<_> = samples
        .iter()
        .filter_map(|&(k, duration)| (k == kind).then_some(duration))
        .collect();
    group.sort_unstable();
    assert_eq!(group.len(), n);
    let largest = group[n - 1];
    if report {
        let below = group
            .iter()
            .filter(|&&d| d < Duration::from_millis(100))
            .count();
        println!(
            "{kind:?}: p50 {:?}, p99 {:?}, max {largest:?}, {below}/{n} below 100 ms",
            group[(n * 50).div_ceil(100) - 1],
            group[(n * 99).div_ceil(100) - 1]
        );
    }
    largest
}

async fn sockets(talks: usize, seats: usize, writes: bool, reads: bool, report: bool) {
    let home = Home::new();
    let _server = home.serve();
    let tables = setup(&home, talks, seats, "measure").await;
    let n = talks * seats;
    let mut tasks = Vec::with_capacity(n * 2);
    for table in &tables {
        for seat in &table.seats {
            if reads {
                tasks.push(Task::Call(
                    Peer::connect(&home).await,
                    Kind::Next,
                    next(&seat.word, false),
                ));
            }
            if writes {
                tasks.push(Task::Call(
                    Peer::connect(&home).await,
                    Kind::Write,
                    say(&seat.code),
                ));
            }
        }
    }
    let samples = measure(tasks).await;
    let (db, _dir) = copy_store(&home);
    must(check_rows(
        &db,
        if writes { keys(&tables) } else { Vec::new() },
    ));
    if writes {
        times(&samples, Kind::Write, n, report);
    }
    if reads {
        times(&samples, Kind::Next, n, report);
    }
}

async fn processes(talks: usize, seats: usize, report: bool) {
    let home = Home::new();
    let _server = home.serve();
    let tables = setup(&home, talks, seats, "process").await;
    let before = Instant::now();
    let mut children = Vec::with_capacity(talks * seats);
    for table in &tables {
        for seat in &table.seats {
            let child = home
                .command(&["say", &seat.code, "fact"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap_or_else(|error| {
                    panic!("Invalid run: the system refused a process: {error}")
                });
            children.push(Process(child));
        }
    }
    let start = Instant::now();
    for child in &mut children {
        let mut input = child.0.stdin.take().unwrap_or_else(|| panic!("No pipe."));
        must(input.write_all(b"The meter has one reading.\n"));
    }
    let end = start + LIMIT;
    while !children.is_empty() && Instant::now() < end {
        children.retain_mut(|child| match must(child.0.try_wait()) {
            Some(status) => {
                assert!(status.success(), "A process refused its answer: {status}");
                false
            }
            None => true,
        });
        if !children.is_empty() {
            sleep(Duration::from_millis(2)).await;
        }
    }
    assert!(children.is_empty(), "Processes did not exit in time.");
    let finished = Instant::now();
    if report {
        println!(
            "Processes: {:?} from signal, {:?} from first start",
            finished - start,
            finished - before
        );
    }
    let (db, _dir) = copy_store(&home);
    must(check_rows(&db, keys(&tables)));
}

async fn waits(talks: usize, seats: usize, stop: bool, report: bool) {
    let home = Home::new();
    let _server = home.serve();
    let tables = setup(&home, talks, seats, "wait").await;
    let waiting = seats - 2;
    let mut setup_peer = Peer::connect(&home).await;
    for table in &tables {
        for seat in &table.seats[..waiting] {
            must(saved(&setup_peer.call(say(&seat.code)).await));
        }
    }
    let extra = if stop {
        setup(&home, 1, seats, "beside").await
    } else {
        Vec::new()
    };
    let mut tasks = Vec::new();
    for table in &tables {
        for seat in &table.seats[..waiting] {
            let mut peer = Peer::connect(&home).await;
            peer.send(request(next(&seat.word, true))).await;
            tasks.push(Task::Wait(peer, stop));
        }
        if stop {
            let call = json!({"op":"stop","talk":table.talk,"id":"stop","lead":table.lead});
            tasks.push(Task::Call(Peer::connect(&home).await, Kind::Stop, call));
        } else {
            for seat in &table.seats[waiting..] {
                tasks.push(Task::Call(
                    Peer::connect(&home).await,
                    Kind::Write,
                    say(&seat.code),
                ));
            }
        }
    }
    if let Some(table) = extra.first() {
        tasks.push(Task::Serial(
            Peer::connect(&home).await,
            table.seats.iter().map(|seat| say(&seat.code)).collect(),
        ));
    }
    let samples = measure(tasks).await;
    let last_card = times(&samples, Kind::Wait, talks * waiting, report);
    let (db, _dir) = copy_store(&home);
    let mut expected = keys(&tables);
    if stop {
        expected.retain(|(_, seat)| *seat <= must(i64::try_from(waiting)));
        expected.extend(keys(&extra));
        times(&samples, Kind::Stop, talks, report);
        times(&samples, Kind::DuringStop, seats, report);
        let stops: i64 = must(db.query_row(
            "SELECT count(*) FROM entry WHERE act='stop'",
            [],
            |r| r.get(0),
        ));
        assert_eq!(stops, must(i64::try_from(talks)));
    } else {
        let last_writer = times(&samples, Kind::Write, talks * 2, report);
        if report {
            println!(
                "Last card after last write: {:?}",
                last_card.saturating_sub(last_writer)
            );
        }
    }
    must(check_rows(&db, expected));
}

fn engine(report: bool) {
    let mut talk = Talk::new(
        TalkId::parse("tload").unwrap_or_else(|| panic!("Invalid talk ID.")),
        must(Format::builtin("decision")),
    );
    let key = [14; 32];
    let env = Env {
        at: 1,
        since_last: Duration::ZERO,
        key: &key,
        seed: &[19; 32],
    };
    let opened = must(decide(
        &talk,
        Input::Open(Open {
            id: RequestId::new("engine".into()).unwrap_or_else(|| panic!("Invalid request ID.")),
            question: "Which room?",
            options: &["Use east.", "Use west."],
            seats: 50,
            width: 5,
            ruling: false,
            groups: 1,
            stay: false,
            again: false,
            door: Door::Relay,
        }),
        &env,
    ));
    for row in opened.drafts {
        must(row.apply(&mut talk));
    }
    let mut samples = Vec::new();
    for (step, answer) in [
        (1, BODY),
        (2, "pass"),
        (3, "score A=8 B=3"),
        (4, "pass"),
        (5, "score A=8 B=3"),
    ] {
        let due = talk.due(MAIN).unwrap_or_else(|| panic!("No step."));
        assert_eq!(due.place.step, step);
        for seat in due.seats {
            let code = talk
                .card(MAIN, seat, &key, false)
                .and_then(|card| card.code)
                .unwrap_or_else(|| panic!("No code."));
            let start = Instant::now();
            let decision = must(decide(
                &talk,
                Input::Say(Say {
                    code: &code,
                    answer: AnswerInput::Relay(answer),
                    door: Door::Relay,
                }),
                &env,
            ));
            assert!(matches!(decision.reply, Reply::Saved(_)));
            for row in decision.drafts {
                must(row.apply(&mut talk));
            }
            samples.push(start.elapsed());
        }
    }
    assert!(
        talk.result(MAIN)
            .is_some_and(|result| result.outcome.is_some())
    );
    if report {
        println!(
            "Engine decide and apply: mean {:?}, max {:?}, {} acts",
            samples.iter().sum::<Duration>() / must(u32::try_from(samples.len())),
            samples.iter().max(),
            samples.len()
        );
    }
}

fn raise_files() {
    let mut limit = getrlimit(Resource::Nofile);
    let target = limit.maximum.unwrap_or(8192).min(8192);
    assert!(target >= 4096, "Invalid run: the file limit is too low.");
    if limit.current.is_some_and(|current| current < target) {
        limit.current = Some(target);
        must(setrlimit(Resource::Nofile, limit));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fifty_clients_save_each_act_once() {
    must(
        timeout(Duration::from_secs(15), async {
            sockets(2, 25, true, false, false).await;
            sockets(2, 25, false, true, false).await;
            sockets(2, 25, true, true, false).await;
            processes(2, 25, false).await;
            waits(2, 27, false, false).await;
            waits(2, 27, true, false).await;
            engine(false);
        })
        .await,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "run separately with the release build"]
async fn one_thousand_clients_report_load_times() {
    raise_files();
    must(
        timeout(LIMIT, async {
            sockets(20, 50, true, false, true).await;
            sockets(20, 50, false, true, true).await;
            sockets(20, 50, true, true, true).await;
            processes(20, 50, true).await;
            waits(25, 42, false, true).await;
            waits(25, 42, true, true).await;
            engine(true);
        })
        .await,
    );
}

#[tokio::test]
async fn the_load_checks_refuse_missing_rows_and_unsaved_answers() {
    let home = Home::new();
    let _server = home.serve();
    let tables = setup(&home, 1, 3, "compare").await;
    let mut peer = Peer::connect(&home).await;
    must(saved(&peer.call(say(&tables[0].seats[0].code)).await));
    let (db, _dir) = copy_store(&home);
    let expected = vec![(tables[0].talk.clone(), 1)];
    must(check_rows(&db, expected.clone()));
    assert_eq!(
        must(db.execute(
            "DELETE FROM body WHERE n IN (SELECT n FROM entry WHERE act='say')",
            []
        )),
        1
    );
    assert_eq!(must(db.execute("DELETE FROM entry WHERE act='say'", [])), 1);
    assert!(check_rows(&db, expected).is_err());
    assert!(saved(&json!({"exit":5,"text":"Not saved."})).is_err());
}
