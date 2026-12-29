//! Measure complete replies and compare them with a copy of the store.
mod support;

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use hall_core::engine::{Env, Input, Open, Reply, Say, decide};
use hall_core::entry::{Door, EntryNo, RequestId, SeatId, TalkId};
use hall_core::format::Format;
use hall_core::talk::{MAIN, Talk};
use hall_core::text::AnswerInput;
use hall_core::view::{Request, SeatCard, Viewer, render};
use rusqlite::Connection;
use rustix::process::{
    Pid, Resource, Signal, getrlimit, kill_process, setrlimit, test_kill_process,
};
use serde_json::{Value, json};
use support::{Home, PROTOCOL, Process, Runner, text, wait_until, wait_within};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::Barrier;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

const LIMIT: Duration = Duration::from_secs(300);
/// The second talk that writes next to a large one.
const BESIDE: usize = 50;
const QUICK_SEAT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/quick-seat.sh");
/// The time that the quick stand-in works, in seconds.
const AGENT: f64 = 0.2;
const BODY: &str = "fact\nThe meter has one reading.";

fn must<T, E: std::fmt::Display>(result: Result<T, E>) -> T {
    result.unwrap_or_else(|error| panic!("{error}"))
}

/// One number of the report on one line: a fixed name, the value, and the most that it should be.
fn number(name: &str, value: f64, limit: f64) {
    // With one test thread, the line of the test program has no end yet.
    println!("\n{name} {value:.3} limit {limit:.3}");
}

fn ms(time: Duration) -> f64 {
    time.as_secs_f64() * 1000.0
}

fn slowest(samples: &[Duration]) -> Duration {
    samples.iter().max().copied().unwrap_or_default()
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
    Beside,
}

/// What ends the step in which the other seats wait.
#[derive(Clone, Copy, Eq, PartialEq)]
enum End {
    Stop,
    /// The last two seats write.
    Write,
    /// The last 16 seats write, and then each of them waits too.
    WriteAndWait,
}

impl End {
    fn writers(self) -> usize {
        if self == Self::WriteAndWait { 16 } else { 2 }
    }
}

enum Task {
    Call(Peer, Kind, Value),
    Wait(Peer, bool),
    WriteAndWait(Peer, Value, Value),
    Serial(Peer, Kind, Vec<Value>),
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
            Self::WriteAndWait(mut peer, write, wait) => {
                must(saved(&peer.call(write).await));
                let written = start.elapsed();
                let card = peer.call(wait).await;
                assert!(card["data"]["code"].is_string(), "{card}");
                vec![(Kind::Write, written), (Kind::Wait, start.elapsed())]
            }
            Self::Serial(mut peer, kind, calls) => {
                let mut times = Vec::with_capacity(calls.len());
                for call in calls {
                    let sent = Instant::now();
                    must(saved(&peer.call(call).await));
                    times.push((kind, sent.elapsed()));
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

/// Each seat of one large talk writes at one signal, and a second talk writes at the same time.
async fn one_talk(seats: usize) {
    let home = Home::new();
    let _server = home.serve();
    let mut tables = setup(&home, 1, seats, "large").await;
    let mut tasks = Vec::with_capacity(seats + 1);
    for seat in &tables[0].seats {
        let peer = Peer::connect(&home).await;
        tasks.push(Task::Call(peer, Kind::Write, say(&seat.code)));
    }
    tables.extend(setup(&home, 1, BESIDE, "beside").await);
    let calls = tables[1].seats.iter().map(|seat| say(&seat.code)).collect();
    let peer = Peer::connect(&home).await;
    tasks.push(Task::Serial(peer, Kind::Beside, calls));
    let samples = measure(tasks).await;
    let (db, _dir) = copy_store(&home);
    must(check_rows(&db, keys(&tables)));
    let write = times(&samples, Kind::Write, seats, false);
    number("one-talk-slowest-write-ms", ms(write), 250.0);
    let beside = times(&samples, Kind::Beside, BESIDE, false);
    number("second-talk-slowest-write-ms", ms(beside), 300.0);
}

/// All seats write the same fact. Return the time from the last write, or from the signal to stop,
/// to the last answer of a wait.
async fn waits(talks: usize, seats: usize, end: End, report: bool) -> Duration {
    let stop = end == End::Stop;
    let home = Home::new();
    let _server = home.serve();
    let tables = setup(&home, talks, seats, "wait").await;
    let writers = end.writers();
    let waiting = seats - writers;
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
                let peer = Peer::connect(&home).await;
                let write = say(&seat.code);
                tasks.push(if end == End::WriteAndWait {
                    Task::WriteAndWait(peer, write, next(&seat.word, true))
                } else {
                    Task::Call(peer, Kind::Write, write)
                });
            }
        }
    }
    if let Some(table) = extra.first() {
        tasks.push(Task::Serial(
            Peer::connect(&home).await,
            Kind::DuringStop,
            table.seats.iter().map(|seat| say(&seat.code)).collect(),
        ));
    }
    let samples = measure(tasks).await;
    let waits = if end == End::WriteAndWait {
        seats
    } else {
        waiting
    };
    let mut last_card = times(&samples, Kind::Wait, talks * waits, report);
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
        let last_writer = times(&samples, Kind::Write, talks * writers, report);
        last_card = last_card.saturating_sub(last_writer);
        if report {
            println!("Last card after last write: {last_card:?}");
        }
    }
    must(check_rows(&db, expected));
    last_card
}

const ENGINE_KEY: [u8; 32] = [14; 32];
/// Two votes, their discussion of two rounds, the facts and the options.
const MOST_ROUNDS: usize = 6;

/// Play a whole talk with no process and no disk. `answer` gives the answer of a seat, and it can
/// save the card of the seat as shown before. Return the time of each act.
fn play(
    format: &str,
    seats: u16,
    options: &[&str],
    mut answer: impl FnMut(&mut Talk, &Env, SeatId) -> String,
) -> Vec<Duration> {
    let mut talk = Talk::new(
        TalkId::parse("tload").unwrap_or_else(|| panic!("Invalid talk ID.")),
        must(Format::builtin(format)),
    );
    let env = Env {
        at: 1,
        since_last: Duration::ZERO,
        key: &ENGINE_KEY,
        seed: &[19; 32],
    };
    let opened = must(decide(
        &talk,
        Input::Open(Open {
            id: RequestId::new("engine".into()).unwrap_or_else(|| panic!("Invalid request ID.")),
            question: "Which room?",
            options,
            seats,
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
    for _ in 0..MOST_ROUNDS {
        if talk.result(MAIN).is_some() {
            break;
        }
        let due = talk.due(MAIN).unwrap_or_else(|| panic!("No step."));
        for seat in due.seats {
            let answer = answer(&mut talk, &env, seat);
            let code = talk
                .card(MAIN, seat, &ENGINE_KEY, false)
                .and_then(|card| card.code)
                .unwrap_or_else(|| panic!("No code."));
            let start = Instant::now();
            let decision = must(decide(
                &talk,
                Input::Say(Say {
                    code: &code,
                    answer: AnswerInput::Relay(&answer),
                    door: Door::Relay,
                }),
                &env,
            ));
            assert!(matches!(decision.reply, Reply::Saved(_)), "{answer}");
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
    samples
}

fn mean(samples: &[Duration]) -> Duration {
    samples.iter().sum::<Duration>() / must(u32::try_from(samples.len()))
}

fn engine(report: bool) {
    let answer = |talk: &mut Talk, _: &Env, _| {
        let step = talk.due(MAIN).map(|due| due.place.step);
        match step {
            Some(1) => BODY,
            Some(3 | 5) => "score A=8 B=3",
            _ => "pass",
        }
        .to_owned()
    };
    let samples = play("decision", 50, &["Use east.", "Use west."], answer);
    if report {
        println!(
            "Engine decide and apply: mean {:?}, max {:?}, {} acts",
            mean(&samples),
            samples.iter().max(),
            samples.len()
        );
    }
}

/// As many texts as the step permits. Each text names as many facts as it can.
fn full_answer(talk: &Talk, seat: SeatId) -> String {
    let card = talk
        .card(MAIN, seat, &ENGINE_KEY, false)
        .unwrap_or_else(|| panic!("No card."));
    let because = |most: usize| {
        let facts: Vec<_> = card
            .facts
            .iter()
            .take(most)
            .map(EntryNo::to_string)
            .collect();
        format!(" --because {}", facts.join(","))
    };
    let text = |n: u16| format!("{seat} read page {n} of the plan of the house. ").repeat(5);
    let decision = !card.plan.options.is_empty();
    let step = &talk.format().steps()[usize::from(card.place.step) - 1];
    let texts = match (step.name.as_str(), card.place.lap) {
        ("facts", _) => (1..=3).map(|n| format!("fact\n{}", text(n))).collect(),
        ("options", _) => vec![format!("option\n{}", text(1))],
        ("objections", 1) if decision => [1, 2]
            .map(|n| format!("objection --to A{}\n{}", because(1), text(n)))
            .to_vec(),
        ("objections", 1) => [1, 2]
            .map(|n| format!("objection --to {}\n{}", card.facts[0], text(n)))
            .to_vec(),
        ("objections", _) => {
            let debts = card.debts.iter().map(|debt| debt.objection);
            debts
                .map(|id| format!("answer --to {id}{}\n{}", because(1), text(1)))
                .collect()
        }
        _ if decision => {
            let points = |i| if i == 0 { 9 } else { 3 };
            let options = card.plan.options.iter().enumerate();
            let scores: Vec<_> = options
                .map(|(i, line)| format!("{}={}", line.label, points(i)))
                .collect();
            vec![format!(
                "score {}{}\n{}",
                scores.join(" "),
                because(3),
                text(1)
            )]
        }
        _ => vec![format!(
            "number {}{}\n{}",
            400 + seat.get(),
            because(3),
            text(1)
        )],
    };
    if texts.is_empty() {
        "pass".into()
    } else {
        texts.join("\n---\n")
    }
}

/// Each seat writes as much as it can, in both formats that take so many seats.
fn full_engine(seats: u16) {
    let people = usize::from(seats);
    // All seats have three acts, 12 write an option, and 5 object. The lot gives the objections to
    // 1 to 5 seats.
    for (format, acts) in [
        ("decision", 3 * people + 12 + 5),
        ("forecast", 3 * people + 5),
    ] {
        let mut cards = Vec::new();
        let mut ids = 0;
        let samples = play(format, seats, &[], |talk, env, seat| {
            let request = Request::RelayCard(SeatCard {
                seat,
                key: &ENGINE_KEY,
                wait: false,
                elapsed: Duration::ZERO,
            });
            let start = Instant::now();
            let card = must(render(talk, MAIN, Viewer::Seat(seat), request));
            let time = start.elapsed();
            let page = card.page.unwrap_or_else(|| panic!("No page."));
            let step = &talk.format().steps()[usize::from(page.place.step) - 1];
            if step.name == "last_vote" {
                cards.push(time);
                ids = ids.max(page.shown.ids.len());
            }
            let shown = Input::Shown {
                place: page.place,
                order: page.order,
                seat,
                shown: page.shown,
                door: Door::Relay,
            };
            let decision = must(decide(talk, shown, env));
            assert!(matches!(decision.reply, Reply::Shown(_)));
            for row in decision.drafts {
                must(row.apply(talk));
            }
            full_answer(talk, seat)
        });
        assert_eq!(cards.len(), people);
        assert!((acts + 1..=acts + 5).contains(&samples.len()));
        let name = |end: &str| format!("engine-{format}-{end}");
        number(&name("mean-ms"), ms(mean(&samples)), 0.5);
        number(&name("slowest-ms"), ms(slowest(&samples)), 250.0);
        number(&name("card-ms"), ms(slowest(&cards)), 20.0);
        number(&name("card-ids"), ids as f64, 200.0);
    }
}

/// The seats that each round of a decision asks, and the texts that they write: 3 facts, 1 option,
/// 1 ballot, 2 objections, and one answer to each objection. The lot gives the objections to 1 to
/// 5 seats.
fn asked(seats: u32, answering: u32) -> [(u32, u32, u32, u32); 6] {
    [
        (1, 1, seats, 3 * seats),
        (2, 1, 12, 12),
        (3, 1, seats, seats),
        (4, 1, 5, 10),
        (4, 2, answering, 10),
        (5, 1, seats, seats),
    ]
}

/// The acts that a runner showed as saved: the seat and the first entry of each.
fn shown_acts(shown: &str) -> Vec<(i64, i64)> {
    let act = |line: &str| {
        let (seat, rest) = line.strip_prefix('s')?.split_once(' ')?;
        let (_, entry) = rest.split_once(": Saved as e")?;
        let (entry, _) = entry.split_once('.')?;
        Some((seat.parse().ok()?, entry.parse().ok()?))
    };
    shown.lines().filter_map(act).collect()
}

/// A kill can lose a receipt after the save. Each receipt that did arrive must name the first row
/// of a different act of its seat. The stand-ins never revise an answer or send a late one.
fn check_receipts(db: &Connection, shown: &str) -> Result<usize, &'static str> {
    let mut query = must(db.prepare("SELECT seat, n, part, late, rev FROM entry WHERE act='say'"));
    let rows = must(query.query_map([], |row| {
        let get = |index: usize| row.get::<_, i64>(index);
        Ok((get(0)?, get(1)?, get(2)?, get(3)?, get(4)?))
    }));
    let mut acts = BTreeSet::new();
    for row in rows {
        let (seat, entry, part, late, revision) = must(row);
        if late != 0 || revision != 0 {
            return Err("A seat sent another answer or answered late.");
        }
        if part == 0 {
            acts.insert((seat, entry));
        }
    }
    let count = acts.len();
    for receipt in shown_acts(shown) {
        if !acts.remove(&receipt) {
            return Err("A receipt has no act of its own.");
        }
    }
    Ok(count)
}

/// One open decision for `hall run`, with a quick stand-in for each agent.
struct Decision {
    home: Home,
    server: Process,
    talk: String,
    lead: String,
    seats: u32,
}

impl Decision {
    fn open(seats: u32) -> Self {
        let home = Home::new();
        let server = home.serve();
        home.stand_in(QUICK_SEAT);
        let count = seats.to_string();
        let args = [
            "open",
            "decision",
            "Which room?",
            "--json",
            "--seats",
            &count,
        ];
        let opened = home.run(&args);
        let opened: Value = must(serde_json::from_slice(&opened.stdout));
        let data = &opened["data"];
        Self {
            talk: string(&data["talk"]).to_owned(),
            lead: string(&data["lead"]).to_owned(),
            home,
            server,
            seats,
        }
    }

    fn run(&self, width: u32) -> Runner {
        let mut command = self.home.runner(&self.talk, &self.lead);
        command.args(["--details", "--claude", &format!("opus={}", self.seats)]);
        command.args(["--width", &width.to_string()]);
        Runner::new(&mut command, &self.home.dir())
    }

    /// The starts that all runners of this talk saved, one byte for each.
    fn starts(&self) -> u32 {
        let path = self.home.path.join(format!("{}.starts", self.talk));
        must(must(fs::metadata(path)).len().try_into())
    }

    /// Each stand-in that worked made one folder.
    fn worked(&self) -> usize {
        must(fs::read_dir(self.home.dir().join("stub"))).count()
    }

    fn wait_for_stand_ins_to_end(&self) {
        let bin = self.home.dir().join("bin");
        let left = || !tool("pgrep", &["-f", &bin.display().to_string()]).is_empty();
        assert!(wait_until(|| !left()), "A stand-in is left.");
    }

    fn extra_starts(&self) -> u32 {
        let (saved, worked) = (self.starts(), must(u32::try_from(self.worked())));
        saved
            .checked_sub(worked)
            .unwrap_or_else(|| panic!("{saved} starts are saved, and {worked} agents worked."))
    }

    /// Kill the process that serves now, and wait until it is gone.
    fn kill_server(&mut self) {
        let pid = self
            .home
            .server_pid()
            .unwrap_or_else(|| panic!("No process."));
        must(kill_process(pid, Signal::KILL));
        assert!(wait_until(|| {
            // The first process is a child of the test, so the test must take its end.
            must(self.server.0.try_wait());
            test_kill_process(pid).is_err()
        }));
    }

    /// No act is lost, doubled or refused, and no stand-in is left. `shown` is the output of all
    /// runners of this talk. Return the number of acts.
    fn check(&self, shown: &str) -> u32 {
        let result = self.home.run(&["result", &self.talk]);
        assert!(result.status.success(), "{result:?}");
        assert!(text(&result.stdout).contains(": ANSWERED. "), "{result:?}");
        assert!(!shown.contains("The hall refused the answer."));
        let (db, _dir) = copy_store(&self.home);
        let mut query = must(db.prepare(
            "SELECT step, lap, count(DISTINCT seat), count(*) FROM entry WHERE act='say' AND late=0 GROUP BY step, lap ORDER BY step, lap",
        ));
        let rows = must(query.query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        }));
        let rows: Vec<(u32, u32, u32, u32)> = must(rows.collect());
        let answering = rows.get(4).map_or(0, |round| round.2);
        assert!((1..=5).contains(&answering), "{rows:?}");
        assert_eq!(rows, asked(self.seats, answering));
        let acts: u32 = rows.iter().map(|round| round.2).sum();
        assert_eq!(must(check_receipts(&db, shown)), acts as usize);
        self.wait_for_stand_ins_to_end();
        acts
    }
}

impl Drop for Decision {
    fn drop(&mut self) {
        // After a kill, a runner starts a process that is no child of the test.
        drop(self.home.stop_on_drop());
    }
}

/// The output of a small program of the system. It is empty if the program finds nothing.
fn tool(name: &str, args: &[&str]) -> String {
    let out = support::output(Command::new(name).args(args));
    // No match is normal when a child or the runner has just ended.
    assert!(matches!(out.status.code(), Some(0 | 1)), "{name}: {out:?}");
    text(&out.stdout).to_owned()
}

#[test]
#[ignore = "run separately with the release build"]
fn twenty_slow_why_peers_use_at_most_ten_percent_more_memory_than_eight() {
    use support::large_why::{self, Peer};

    let home = Home::new();
    let mut process = home.serve();
    let talk = large_why::ended(&mut Peer::new(&home), "memory", 610);
    process.kill();
    let process = home.serve();
    let pid = process.0.id().to_string();
    let peak = || {
        (0..5)
            .map(|_| {
                thread::sleep(Duration::from_millis(20));
                must(
                    tool("ps", &["-o", "rss=", "-p", &pid])
                        .trim()
                        .parse::<usize>(),
                )
            })
            .max()
            .unwrap_or_else(|| panic!("No memory sample."))
    };

    let mut eight = large_why::waiting(&home, &talk, 8);
    for peer in &mut eight {
        peer.wait_for_answer();
    }
    let before = peak();
    let twelve = large_why::waiting(&home, &talk, 12);
    let after = peak();
    assert!(before > 0);
    assert!(
        after * 10 <= before * 11,
        "8 peers: {before} KiB; 20 peers: {after} KiB"
    );
    println!("8 peers: {before} KiB; 20 peers: {after} KiB");
    drop((eight, twelve));
}

/// The most that one look saw.
#[derive(Default)]
struct Most {
    agents: usize,
    files: usize,
    memory: usize,
}

impl Most {
    /// Look at the children and the open files of the runner, and at the memory of both programs.
    fn look(&mut self, runner: Pid, server: Pid) {
        let (runner, server) = (runner.as_raw_nonzero(), server.as_raw_nonzero());
        let agents = tool("pgrep", &["-P", &runner.to_string()]);
        self.agents = self.agents.max(agents.lines().count());
        let files = if cfg!(target_os = "linux") {
            fs::read_dir(format!("/proc/{runner}/fd")).map_or(0, Iterator::count)
        } else {
            let numbers = ["-a", "-d", "0-8191", "-F", "f", "-p"];
            let files = tool(
                "/usr/sbin/lsof",
                &[&numbers[..], &[&runner.to_string()]].concat(),
            );
            files.lines().filter(|line| line.starts_with('f')).count()
        };
        self.files = self.files.max(files);
        let memory = tool("ps", &["-o", "rss=", "-p", &format!("{runner},{server}")]);
        let memory = memory
            .split_whitespace()
            .map(|size| must(size.parse::<usize>()));
        self.memory = self.memory.max(memory.sum());
    }
}

/// Run a whole talk with this width. Return its time, and look at both programs each second.
fn whole_run(seats: u32, width: u32) -> Duration {
    let play = Decision::open(seats);
    let server = play
        .home
        .server_pid()
        .unwrap_or_else(|| panic!("No process."));
    let start = Instant::now();
    let runner = play.run(width);
    let pid = Pid::from_child(&runner.process.0);
    let (exit, shown, time, most) = thread::scope(|scope| {
        let (end, ended) = mpsc::channel::<()>();
        let looks = scope.spawn(move || {
            let mut most = Most::default();
            for _ in 0..LIMIT.as_secs() {
                most.look(pid, server);
                if ended.recv_timeout(Duration::from_secs(1))
                    != Err(mpsc::RecvTimeoutError::Timeout)
                {
                    break;
                }
            }
            most
        });
        let (exit, shown) = runner.end_within(LIMIT);
        let time = start.elapsed();
        drop(end);
        let most = looks.join().unwrap_or_else(|_| panic!("No look."));
        (exit, shown, time, most)
    });
    assert_eq!(exit, Some(0), "{}", tail(&shown));
    let acts = play.check(&shown);
    let saved = shown_acts(&shown).len();
    assert_eq!((play.starts(), play.worked()), (acts, saved));
    assert_eq!(saved, acts as usize);
    assert!(most.agents <= width as usize, "{} agents", most.agents);
    // A look that finds nothing would pass each limit.
    assert!(most.agents > 0 && most.files > 0 && most.memory > 0);

    let name = |end: &str| format!("run-w{width}-{end}");
    let rounds = f64::from(rounds(seats, width));
    let added = |count: f64| 1000.0 * (time.as_secs_f64() - rounds * AGENT) / count;
    // The plan is 0.2 s for the agents of a round and 0.1 s for the hall.
    number(&name("seconds"), time.as_secs_f64(), rounds * (AGENT + 0.1));
    number(&name("starts"), acts.into(), most_acts(seats).into());
    number(&name("added-ms-each-round"), added(rounds), 100.0);
    number(&name("added-ms-each-start"), added(acts.into()), 100.0);
    number(&name("most-agents"), most.agents as f64, width.into());
    number(&name("most-files"), most.files as f64, 400.0);
    number(&name("most-memory-mb"), most.memory as f64 / 1024.0, 500.0);
    replay(&play, width);
    time
}

/// Check the saved decision and report the replay time and the largest saved row.
fn replay(play: &Decision, width: u32) {
    let name = |end: &str| format!("run-w{width}-{end}");
    let start = Instant::now();
    let verified = play.home.run(&["verify", &play.talk]);
    number(&name("replay-ms"), ms(start.elapsed()), 2000.0);
    assert!(
        verified.status.success() && text(&verified.stdout).contains("Checked 1 talk"),
        "{verified:?}"
    );
    let (db, _dir) = copy_store(&play.home);
    let query = "SELECT max(length(data)) FROM entry";
    let row: u32 = must(db.query_row(query, [], |row| row.get(0)));
    number(&name("largest-row-kb"), f64::from(row) / 1024.0, 512.0);
}

/// How many times the runner fills its width.
fn rounds(seats: u32, width: u32) -> u32 {
    let round = |round: &(_, _, u32, _)| round.2.div_ceil(width);
    asked(seats, 5).iter().map(round).sum()
}

fn most_acts(seats: u32) -> u32 {
    asked(seats, 5).iter().map(|round| round.2).sum()
}

fn tail(shown: &str) -> &str {
    let start = shown.len().saturating_sub(1000);
    shown.get(start..).unwrap_or(shown)
}

/// What a kill hits, and the start of the line of the step in which it comes.
#[derive(Clone, Copy)]
enum Cut {
    Runner(&'static str),
    Process(&'static str),
    /// The process comes back at once, so the runner can go on.
    ProcessBack(&'static str),
}

const FACTS: Cut = Cut::Runner("\nStep 1 (facts) ");
const FIRST_VOTE: Cut = Cut::Process("\nStep 3 (first vote) ");
const LAST_VOTE: Cut = Cut::ProcessBack("\nStep 5 (last vote) ");

/// After a kill, the runner goes on, or the same command does.
fn cut_run(seats: u32, width: u32, cuts: &[Cut]) {
    let mut play = Decision::open(seats);
    let mut all = String::new();
    let mut ended = false;
    let mut extra = 0;
    for &cut in cuts {
        let (Cut::Runner(step) | Cut::Process(step) | Cut::ProcessBack(step)) = cut;
        let runner = play.run(width);
        // Some agents of the step are saved, and others work.
        let is_in_step = || {
            let shown = runner.text();
            let part = shown.split_once(step).map_or("", |(_, part)| part);
            let saved = shown_acts(part).len();
            assert!(saved < seats as usize, "The cut missed {step}");
            saved >= width as usize
        };
        assert!(wait_within(LIMIT, is_in_step), "{}", tail(&runner.text()));
        let ends: &[Option<i32>] = match cut {
            Cut::Runner(_) => {
                runner.signal(Signal::KILL);
                &[None]
            }
            Cut::Process(_) => {
                play.kill_server();
                &[Some(5)]
            }
            Cut::ProcessBack(_) => {
                play.kill_server();
                play.server = play.home.serve();
                // On a slow computer the runner can end before the process is back.
                &[Some(0), Some(5)]
            }
        };
        let (exit, shown) = runner.end_within(LIMIT);
        assert!(ends.contains(&exit), "{exit:?} {}", tail(&shown));
        play.wait_for_stand_ins_to_end();
        let now = play.extra_starts();
        let allowed = if matches!(cut, Cut::Runner(_)) {
            width
        } else {
            0
        };
        assert!(
            (extra..=extra + allowed).contains(&now),
            "After the cut in {step:?}, extra starts changed from {extra} to {now}."
        );
        extra = now;
        all.push_str(&shown);
        ended = exit == Some(0);
    }
    if !ended {
        let (exit, shown) = play.run(width).end_within(LIMIT);
        assert_eq!(exit, Some(0), "{}", tail(&shown));
        all.push_str(&shown);
    }
    play.check(&all);
    assert_eq!(
        play.extra_starts(),
        extra,
        "The restart changed the extra starts."
    );
    let lost = must(u32::try_from(cuts.len())) * width;
    let limit = most_acts(seats) + lost;
    number("kills-starts", play.starts().into(), limit.into());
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
            waits(2, 27, End::Write, false).await;
            waits(2, 27, End::Stop, false).await;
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
            waits(25, 42, End::Write, true).await;
            waits(25, 42, End::Stop, true).await;
            engine(true);
        })
        .await,
    );
}

/// The whole load of one large talk, in the small form.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sixty_seats_of_one_talk_write_the_same_fact_and_get_their_cards() {
    raise_files();
    must(
        timeout(Duration::from_secs(15), async {
            one_talk(60).await;
            waits(1, 60, End::WriteAndWait, false).await;
        })
        .await,
    );
}

#[test]
fn sixty_seats_write_as_much_as_they_can() {
    full_engine(60);
}

#[test]
fn a_run_above_fifty_seats_comes_to_its_answer() {
    whole_run(51, 10);
}

#[test]
fn a_run_above_fifty_seats_loses_no_act_when_the_runner_or_the_process_is_killed() {
    // A runner looks some seconds for a process that does not come back, so only the large form has
    // this cut.
    cut_run(51, 10, &[FACTS, LAST_VOTE]);
}

#[test]
#[ignore = "run separately with the release build"]
fn five_hundred_seats_1_engine() {
    full_engine(500);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "run separately with the release build"]
async fn five_hundred_seats_2_clients() {
    raise_files();
    must(
        timeout(LIMIT, async {
            one_talk(500).await;
            let last_card = waits(1, 500, End::WriteAndWait, false).await;
            number("same-fact-last-card-ms", ms(last_card), 1000.0);
        })
        .await,
    );
}

#[test]
#[ignore = "run separately with the release build"]
fn five_hundred_seats_3_runs() {
    let wide = whole_run(500, 50).as_secs_f64();
    let narrow = whole_run(500, 16).as_secs_f64();
    let formula = wide / f64::from(rounds(500, 50)) * f64::from(rounds(500, 16));
    let off = 100.0 * (narrow / formula - 1.0).abs();
    number("run-w16-off-formula-percent", off, 20.0);
}

#[test]
#[ignore = "run separately with the release build"]
fn five_hundred_seats_4_kills() {
    cut_run(500, 50, &[FACTS, FIRST_VOTE, LAST_VOTE]);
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
    let entry: i64 =
        must(db.query_row("SELECT n FROM entry WHERE act='say'", [], |row| row.get(0)));
    let receipt = format!("s1 model: Saved as e{entry}.\n");
    assert_eq!(check_receipts(&db, &receipt), Ok(1));
    assert!(check_receipts(&db, &receipt.repeat(2)).is_err());
    assert!(check_receipts(&db, &receipt.replace("s1", "s2")).is_err());
    must(db.execute("UPDATE entry SET late=1 WHERE n=?", [entry]));
    assert!(check_receipts(&db, &receipt).is_err());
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
