//! Carry a talk to its end with agents. For each due seat, start a fresh agent, give it the
//! card and send its last message as the answer.

pub mod ask;
mod check;
mod files;
mod screen;

use std::fmt::Write;
use std::fs::File;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

use hall_core::engine::NoAnswer;
use hall_core::entry::SeatId;
use hall_core::talk::Outcome;
use hall_core::text::{AnswerError, escape, rows};
use hall_core::view::{RULING, seat_list};
use serde::Deserialize;
use serde_json::json;
use tokio::signal::unix::{SignalKind, signal};

use crate::cli::label;
use crate::client;
use crate::host::{self, Error, Home};
use crate::seat::{self, Failure, Form, Halt, Launch, Program, Report, Tool};
use crate::wire::{At, Command, Limit, Request, Response, Source};
use check::Unchecked;
use files::{Count, Words, Work, seat_lock, words};
use screen::{Screen, Stopped};

const ROUND: Duration = Duration::from_secs(1);
// Far above the 74 hours of a talk. Most rounds take a second.
const ROUNDS: usize = 5_000_000;
const AGENT_TIME: Duration = Duration::from_secs(5 * 60);
const PAUSES: [Duration; 2] = [Duration::from_secs(5), Duration::from_secs(20)];
const TRIES: usize = 3;
/// The most calls at the same time. The queue of the process has only 128 places on a Mac, and
/// other clients need some of them.
const GROUP: usize = 50;
const MAX_STARTS: u64 = u16::MAX as u64;
// An escape makes a sign at most six times longer, so the answer still fits on a line.
const ANSWER_CAP: usize = 128 * 1024;
// A program that the hall ended can hold the lock of its seat for a moment.
const LOCK_MOMENT: Duration = Duration::from_secs(5);
const END_TIME: Duration = Duration::from_secs(10);
// A step that takes longer than this says again which seats it waits for.
const LONG_STEP: Duration = Duration::from_secs(30);
/// The short screen has lines and commands for at most this many single seats.
const FEW: usize = 5;
const LOST: &str = "Not known if saved. Run the same command again.";
const NO_START: &str = "The program did not start.";
const OUTDATED: &str = "An order came before this answer. The seat gets a new card.";

pub struct Options {
    pub talk: String,
    pub lead: Option<String>,
    /// The models of the seats s1, s2 and so on. Each one has its number of seats.
    pub models: Vec<(Program, String, u16)>,
    pub dir: Option<String>,
    /// The number of agents at a time. Without it the runner takes the width of the talk.
    pub width: Option<u16>,
    pub retries: u16,
    pub starts: Option<u16>,
    /// Show a line for each answer and each refused try.
    pub details: bool,
}

/// Give the seats of Codex to the models of Claude Code, in turn from the first one.
pub fn without_codex(models: Vec<(Program, String, u16)>) -> Option<Vec<(Program, String, u16)>> {
    let (mut claude, codex): (Vec<_>, Vec<_>) = models
        .into_iter()
        .partition(|(program, ..)| *program == Program::Claude);
    let names: Vec<_> = claude.iter().map(|(_, name, _)| name.clone()).collect();
    if names.is_empty() {
        return None;
    }
    let moved = codex.iter().map(|(.., n)| usize::from(*n)).sum();
    let moved = names.into_iter().cycle().take(moved);
    claude.extend(moved.map(|name| (Program::Claude, name, 1)));
    Some(claude)
}

struct Model {
    tool: Rc<Tool>,
    name: String,
}

impl Model {
    fn label(&self) -> String {
        format!("{} {}", self.tool.program.name(), self.name)
    }

    fn family(&self) -> String {
        let sign = |c: char| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '-'
            }
        };
        let name = format!("{}-{}", self.tool.program.name(), self.name);
        let name: String = name.chars().take(64).map(sign).collect();
        name.trim_end_matches('-').to_owned()
    }
}

#[derive(Default)]
struct Total {
    tokens: Option<u64>,
    price: Option<f64>,
    /// The number of reports that had a number of tokens.
    reports: u64,
}

impl Total {
    fn add(&mut self, report: &Report) {
        self.join(&Self {
            tokens: report.tokens,
            price: report.price,
            reports: report.tokens.is_some().into(),
        });
    }

    fn join(&mut self, other: &Self) {
        self.reports += other.reports;
        if let Some(n) = other.tokens {
            self.tokens = Some(self.tokens.unwrap_or(0).saturating_add(n));
        }
        if let Some(price) = other.price {
            self.price = Some(self.price.unwrap_or(0.0) + price);
        }
    }

    fn text(&self) -> String {
        let mut text = self
            .tokens
            .map_or_else(|| "no tokens reported".into(), |n| format!("{n} tokens"));
        if let Some(price) = self.price {
            text.push_str(&format!(", ${price:.4}"));
        }
        text
    }
}

/// The run, the step and the lap that an answer belongs to.
type Act = (u32, u16, u16);

/// The part of a card that a start needs.
struct Task {
    text: String,
    code: String,
    left: u64,
}

struct Running {
    act: Act,
    order: u32,
    code: String,
    halt: Halt,
    /// This keeps other runners from the seat until the answer is saved.
    lock: Option<File>,
}

#[derive(Default)]
struct Seat {
    name: String,
    word: String,
    model: usize,
    act: Act,
    /// The newest order. A new one gives the seat its tries again.
    order: u32,
    tries: u16,
    /// The number of failed programs for this act.
    failed: usize,
    /// The number of tries for this act that failed because of the program itself.
    faults: u16,
    after: Option<Instant>,
    /// The reason of the last refusal, for the next card of this act.
    reason: Option<String>,
    /// The seat gets no more start for this act.
    silent: bool,
    /// The hall knows that the seat gives no answer for this act.
    told: bool,
    /// The seat gets no more start from this runner.
    barred: bool,
    running: Option<Running>,
    ended: Option<Instant>,
    /// A line said that another program has the lock of this seat. A free lock ends this.
    waits: bool,
    /// The number of the newest start, for the name of a kept answer.
    #[cfg(debug_assertions)]
    start: u64,
}

impl Seat {
    /// No try of this act is left, and each one failed because of the program itself.
    fn is_broken(&self, retries: u16) -> bool {
        self.tries > retries && self.faults == self.tries
    }
}

#[derive(Deserialize)]
struct Due {
    run: u32,
    step: u16,
    lap: u16,
    seats: Vec<SeatId>,
    holding: Vec<SeatId>,
    ruling: bool,
    name: String,
    order: u32,
    no_answer: Vec<NoAnswer>,
    next: String,
    asked: Option<usize>,
    kind: Option<screen::Kind>,
    last_closed: Option<Act>,
    outcome: Option<Outcome>,
}

impl Due {
    /// The asked agents of this step that answered, and the number that it asked.
    fn answered(&self) -> Option<(usize, usize)> {
        let asked = self.asked?;
        Some((asked.checked_sub(self.seats.len())?, asked))
    }

    /// A second round exists only in a discussion. It asks only the agents that still owe a reply.
    fn is_later_round(&self) -> bool {
        self.lap > 1
    }

    /// Whether `ask` can go on without the agents that gave no answer. In a later round each agent
    /// of the talk counts, because one that was not asked is not absent.
    fn can_go_on(&self, all: usize) -> bool {
        if self.is_later_round() {
            self.seats.len() * 2 < all
        } else {
            self.answered()
                .is_some_and(|(answered, asked)| answered * 2 > asked)
        }
    }
}

/// Why a try failed.
enum Cause {
    /// The program did not start, or it ended with an error.
    Program,
    /// The program gave no answer and reported an error.
    Reported,
    /// The output of the program was too long.
    Output,
    /// The program gave no answer and reported no error.
    Silent,
    /// The program works, but the hall refused its answer.
    Refused,
}

/// What the due seats of one program show about it in this act.
enum Health {
    /// A seat can still answer, so it is too early to say.
    Early,
    Works,
    /// Each try of each of these seats failed because of the program itself.
    Broken(Vec<SeatId>),
}

/// The seat at a place in the list of the runner.
fn seat_at(i: usize) -> Option<SeatId> {
    u16::try_from(i + 1).ok().and_then(SeatId::new)
}

/// The place of a seat in the list of the runner.
fn index(seat: SeatId) -> usize {
    usize::from(seat.get()) - 1
}

/// The size of the talk, from the answer to the first call.
#[derive(Deserialize)]
struct Size {
    seats: u16,
    width: u16,
}

#[derive(Deserialize)]
struct Card {
    code: Option<String>,
    left: u64,
    /// The seat still owes an answer. Another runner can have saved one after the last look.
    due: bool,
}

enum Event {
    Ended(usize, Report),
    Stop,
}

/// An answer that is ready for the hall.
struct Ready {
    seat: usize,
    /// This has the lock of the seat, so the lock stays until the answer is saved.
    running: Running,
    answer: String,
    report: Report,
    /// An order came after the start.
    old: bool,
}

/// The closed steps that a seat left without an answer, from the last look at the talk.
#[derive(Default)]
struct Closed(Option<Vec<NoAnswer>>);

impl Closed {
    /// Give one line for each step that closed after the last look. The first look has no news.
    fn news(&mut self, now: &[NoAnswer]) -> Vec<String> {
        let seen = self.0.replace(now.to_vec());
        let seen = seen.as_deref().unwrap_or(now);
        now.iter()
            .filter(|round| !seen.contains(round))
            .map(|round| {
                format!(
                    "Step {} ({}) closed with no answer from {}.",
                    round.step,
                    round.name,
                    seat_list(&round.seats)
                )
            })
            .collect()
    }
}

/// The last line about the present step.
#[derive(Default)]
struct Progress {
    act: Act,
    seats: Vec<SeatId>,
    shown: Option<Instant>,
    asked: usize,
    said_late: bool,
}

impl Progress {
    /// Give one line when a step starts. A long step gets one more line each time that fewer
    /// seats work, but not for each answer.
    fn news(&mut self, due: &Due, now: Instant) -> Option<String> {
        let act = (due.run, due.step, due.lap);
        let is_new = self.shown.is_none() || self.act != act;
        let is_long = self
            .shown
            .is_some_and(|shown| now.saturating_duration_since(shown) >= LONG_STEP);
        let mut seats = due.holding.clone();
        seats.sort_unstable();
        if seats.is_empty() || !(is_new || is_long && self.seats != seats) {
            return None;
        }
        let names = seat_list(&seats);
        *self = Self {
            act,
            seats,
            shown: Some(now),
            ..Self::default()
        };
        Some(format!(
            "Step {} ({}) waits for {names}.",
            due.step, due.name
        ))
    }
}

/// The seats that have a line in this step on the short screen.
#[derive(Default)]
struct Lines {
    act: Act,
    seats: Vec<usize>,
    /// The line about the other seats was shown.
    is_full: bool,
    failures: Vec<String>,
}

struct Runner<'a> {
    home: &'a Home,
    talk: String,
    /// The lead word of the talk, from its private file.
    lead: String,
    models: Vec<Model>,
    totals: Vec<Total>,
    seats: Vec<Seat>,
    work: Work,
    count: Count,
    used: u64,
    cap: u64,
    /// The number of seats of the talk.
    all: usize,
    width: usize,
    retries: u16,
    stop: Arc<AtomicBool>,
    /// The stop event has been read from the queue.
    saw_stop: bool,
    /// The number of test agents that a stop ended.
    ended: usize,
    send: Sender<Event>,
    receive: Receiver<Event>,
    closed: Closed,
    progress: Progress,
    lines: Lines,
    /// Show a line for each answer and each refused try.
    details: bool,
    screen: Screen,
    stopped: Option<Stopped>,
    show: &'a mut dyn FnMut(&str),
}

/// An error is the last response of the runner.
type Step<T> = Result<T, Response>;

/// The text does not go out, because `run` sees the stop too.
fn go_on(stop: &AtomicBool) -> Step<()> {
    if stop.load(Ordering::Relaxed) {
        return Err(Response::text(1, "Stopped."));
    }
    Ok(())
}

/// Send one call. After lost contact send the same bytes again, but not without end.
fn reach(
    home: &Home,
    stop: &AtomicBool,
    missing: Option<&str>,
    call: impl Fn() -> Command,
) -> Step<Response> {
    let send = || {
        client::call_open_or(
            home,
            Request {
                door: Source::Relay,
                call: call(),
            },
            missing,
        )
    };
    let mut reply = send();
    for _ in 1..TRIES {
        if reply.exit != 5 || reply.limit().is_some() {
            break;
        }
        go_on(stop)?;
        sleep(ROUND);
        reply = send();
    }
    Ok(reply)
}

/// The one owner of a stop by a signal, for the sign-in check and then for the runner.
struct Signals {
    stop: Arc<AtomicBool>,
    send: Sender<Event>,
    receive: Receiver<Event>,
}

impl Signals {
    fn new() -> Self {
        let (send, receive) = mpsc::channel();
        Self {
            stop: Arc::default(),
            send,
            receive,
        }
    }
}

fn watch(stop: &Arc<AtomicBool>, send: &Sender<Event>) -> Step<()> {
    watch_signals(stop.clone(), send.clone())
        .map_err(|_| Response::text(5, "The hall could not watch for a stop. No agent started."))
}

pub fn run(home: &Home, door: Source, options: Options, show: &mut dyn FnMut(&str)) -> Response {
    run_with(home, door, options, Screen::Run, Signals::new(), show)
}

fn run_with(
    home: &Home,
    door: Source,
    options: Options,
    screen: Screen,
    signals: Signals,
    show: &mut dyn FnMut(&str),
) -> Response {
    let mut runner = match prepare(home, door, options, screen, signals, show) {
        Ok(runner) => runner,
        Err(response) => return response,
    };
    let result = runner.carry();
    // No agent goes on after this, for each reason of the end.
    let ended = runner.end_agents() + runner.ended;
    let mut response = match result {
        _ if runner.is_stopped() => {
            let agents = if ended == 1 { "agent" } else { "agents" };
            runner.stopped = Some(Stopped::Signal);
            let next = if runner.screen.person() {
                ""
            } else {
                " Nothing saved is lost. Run the same command again."
            };
            Response::text(1, format!("Stopped. {ended} {agents} ended.{next}"))
        }
        Ok(response) | Err(response) => response,
    };
    let missing = runner.missing();
    if runner.screen.is_ask() {
        runner.finish_ask(&mut response, &missing);
    } else {
        runner.show_totals(&missing);
    }
    response.data = Some(runner.data(missing.ok()));
    response
}

fn offline(error: Error) -> Response {
    Response::text(5, error.to_string())
}

/// End with the short result.
fn with_result(home: &Home, talk: &str, end: Response) -> Response {
    put_result(end, &read_result(home, talk, false))
}

fn read_result(home: &Home, talk: &str, person: bool) -> Response {
    let call = Command::Result {
        talk: talk.to_owned(),
        json: false,
        details: false,
        same: Vec::new(),
        person,
    };
    let door = if person {
        Source::Terminal
    } else {
        Source::Relay
    };
    client::call_open(home, Request { door, call })
}

/// The last line of an end names the command of the result, so the result takes its place.
/// Without a result this line stays, because the talk ended all the same.
fn put_result(mut end: Response, result: &Response) -> Response {
    if result.exit == 0 {
        let start = end.text.rfind('\n').map_or(0, |last| last + 1);
        end.text.replace_range(start.., &result.text);
    }
    end
}

/// Check all that can refuse the run. No agent program starts here.
fn prepare<'a>(
    home: &'a Home,
    door: Source,
    options: Options,
    screen: Screen,
    signals: Signals,
    show: &'a mut dyn FnMut(&str),
) -> Step<Runner<'a>> {
    host::raise_file_limit().map_err(|_| {
        Response::text(
            5,
            "The hall could not raise its limit of open files. No agent started.",
        )
    })?;
    let talk = options.talk;
    let call = Command::Run {
        talk: talk.clone(),
        lead: options.lead,
    };
    let permit = client::call(home, Request { door, call }, |_| Ok(()));
    // An error, an ended talk and a ruling that waits have no data.
    if permit.exit != 0 || permit.data.is_none() {
        return Err(match permit.exit {
            0 | 3 => with_result(home, &talk, permit),
            _ => permit,
        });
    }
    let Size { seats, width } = parse(permit)?;
    let all = usize::from(seats);
    let asked: usize = options.models.iter().map(|(.., n)| usize::from(*n)).sum();
    if asked > all {
        return Err(Response::text(
            2,
            format!(
                "You gave models for {asked} seats, but {talk} has {all} seats. Give models for at most {all} seats."
            ),
        ));
    }
    let Words { lead, seats: words } = words(home, &talk, all)
        .map_err(offline)?
        .ok_or_else(|| words_damaged(&talk))?;
    let work = match &options.dir {
        Some(dir) => Work::given(home, dir).map_err(|error| {
            Response::text(2, format!("{error} Run the command with another folder."))
        })?,
        None => Work::empty(home).map_err(offline)?,
    };

    let mut tools: Vec<Rc<Tool>> = Vec::new();
    let mut models: Vec<Model> = Vec::new();
    let mut words = words.into_iter().enumerate();
    let mut seats = Vec::new();
    for (program, name, n) in options.models {
        let tool = match tools.iter().find(|tool| tool.program == program) {
            Some(tool) => tool.clone(),
            None => {
                let tool = Rc::new(find(program)?);
                tools.push(tool.clone());
                tool
            }
        };
        let known = models
            .iter()
            .position(|model| model.tool.program == program && model.name == name);
        let model = known.unwrap_or(models.len());
        if known.is_none() {
            models.push(Model { tool, name });
        }
        seats.extend(words.by_ref().take(n.into()).map(|(i, word)| Seat {
            name: format!("s{}", i + 1),
            word,
            model,
            ..Seat::default()
        }));
    }
    let count = Count::open(home, &talk).map_err(offline)?;
    let used = count.read().map_err(offline)?;
    let Signals {
        stop,
        send,
        receive,
    } = signals;
    Ok(Runner {
        home,
        talk,
        lead,
        totals: models.iter().map(|_| Total::default()).collect(),
        models,
        seats,
        work,
        count,
        used,
        cap: cap(options.starts, all),
        all,
        width: options.width.unwrap_or(width).into(),
        retries: options.retries,
        stop,
        saw_stop: false,
        ended: 0,
        send,
        receive,
        closed: Closed::default(),
        progress: Progress::default(),
        lines: Lines::default(),
        details: options.details,
        screen,
        stopped: None,
        show,
    })
}

/// The most starts of one talk, for all its runners.
fn cap(starts: Option<u16>, seats: usize) -> u64 {
    starts.map_or(12 * seats as u64, u64::from)
}

fn find(program: Program) -> Step<Tool> {
    tool(program).ok_or_else(|| {
        let name = program.name();
        Response::text(
            2,
            format!(
                "The program {name} is in no absolute folder of PATH. Install it, or leave out --{name}."
            ),
        )
    })
}

/// The program of the caller's PATH, with the environment of its starts.
fn tool(program: Program) -> Option<Tool> {
    let get = |name: &str| std::env::var_os(name);
    let path = program.find(get("PATH").as_deref())?;
    Some(Tool {
        program,
        path,
        env: program.environment(get),
    })
}

fn words_damaged(talk: &str) -> Response {
    Response::text(
        5,
        format!(
            "The words file of {talk} is absent or damaged. Run hall serve --stop. Then run the same command again. The hall then writes the file again."
        ),
    )
}

/// The limit of one agent.
fn agent_time() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(time) = test_time("HALL_TEST_AGENT_MS") {
        return time;
    }
    AGENT_TIME
}

/// The pause after a failed program.
fn pause(failed: usize) -> Duration {
    #[cfg(debug_assertions)]
    if let Some(time) = test_time("HALL_TEST_PAUSE_MS") {
        return time;
    }
    PAUSES[failed.min(PAUSES.len() - 1)]
}

#[cfg(debug_assertions)]
fn test_time(name: &str) -> Option<Duration> {
    let time = std::env::var(name).ok()?.parse().ok()?;
    Some(Duration::from_millis(time))
}

impl Runner<'_> {
    fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn go_on(&self) -> Step<()> {
        go_on(&self.stop)
    }

    fn carry(&mut self) -> Step<Response> {
        // `ask` watches from before its sign-in check.
        if !self.screen.is_ask() {
            watch(&self.stop, &self.send)?;
        }
        self.show_plan();
        match self.check_codex() {
            Ok(true) => (),
            Ok(false) => return Err(self.at_cap()),
            Err(Unchecked::End(end)) => return Err(end),
            Err(Unchecked::Fault(reason) | Unchecked::Hang(reason)) => {
                let step = self.screen.claude_step().unwrap_or_else(|| {
                    "Repair the program, then run the same command again. Or add --no-codex to it."
                        .into()
                });
                return Err(Response::text(1, format!("{reason}\n{step}")));
            }
        }
        self.join()?;
        for _ in 0..ROUNDS {
            self.go_on()?;
            let due = self.due()?;
            if !self.screen.person() {
                for line in self.closed.news(&due.no_answer) {
                    (self.show)(&line);
                }
            }
            // A result exists, or a ruling waits. An agent can not add to it.
            if due.next == format!("hall result {}", self.talk) {
                if self.screen.person() {
                    return Ok(self.person_result(&due));
                }
                let state = if due.ruling {
                    format!("waits for a ruling.\n{RULING}\n")
                } else {
                    "ended. ".into()
                };
                let line = format!("{0} {state}Run hall result {0}.", self.talk);
                return Ok(with_result(self.home, &self.talk, Response::text(0, line)));
            }
            let now = Instant::now();
            let line = if self.screen.person() {
                self.progress.person_news(&due, now)?
            } else {
                self.progress.news(&due, now)
            };
            if let Some(line) = line {
                (self.show)(&line);
            }
            self.turn((due.run, due.step, due.lap), due.order);
            if self.say_silent(&due)? {
                // The step can be closed now, and a start for it would be lost.
                continue;
            }
            let at_cap = !self.start_due(&due)?;
            if at_cap && self.seats.iter().all(|seat| seat.running.is_none()) {
                return Err(self.at_cap());
            }
            self.wait()?;
        }
        Err(Response::text(
            1,
            "The runner reached its limit of rounds. Run the same command again.",
        ))
    }

    fn show_plan(&mut self) {
        if self.screen.person() {
            self.person_plan();
            return;
        }
        let mut text = if self.screen.is_ask() {
            self.ask_log_plan()
        } else {
            self.run_plan()
        };
        self.log_folder(&mut text);
        (self.show)(&text);
    }

    fn run_plan(&self) -> String {
        let mut text = format!(
            "Talk {}, {} seats.\nStarts: at most {}, {} used.\n",
            self.talk, self.all, self.cap, self.used
        );
        if self.details {
            for seat in &self.seats {
                let model = self.models[seat.model].label();
                text.push_str(&format!("{}: {model}\n", seat.name));
            }
        } else {
            for (i, model) in self.models.iter().enumerate() {
                let has_model = |&place: &usize| self.seats[place].model == i;
                let seats = (0..self.seats.len()).filter(has_model);
                let seats: Vec<_> = seats.filter_map(seat_at).collect();
                text.push_str(&format!("{}: {}\n", seat_list(&seats), model.label()));
            }
        }
        let rest: Vec<_> = (self.seats.len()..self.all).filter_map(seat_at).collect();
        if !rest.is_empty() {
            text.push_str(&format!(
                "This runner does not carry {}.\n",
                seat_list(&rest)
            ));
        }
        text
    }

    fn log_folder(&self, text: &mut String) {
        let has = |program| {
            self.models
                .iter()
                .any(|model| model.tool.program == program)
        };
        let vendors: Vec<_> = [Program::Claude, Program::Codex]
            .into_iter()
            .filter(|&program| has(program))
            .map(Program::vendor)
            .collect();
        text.push_str(&format!(
            "The text of this talk goes to: {}.\n",
            vendors.join(", ")
        ));
        if self.work.is_given() {
            let path = escape(&self.work.path.to_string_lossy());
            text.push_str(&format!("Folder that the agents can read: {path}"));
        } else {
            text.push_str("The agents get no folder.");
            if self.screen.is_ask() {
                text.push_str("\nAdd --dir . to let them read this one.");
            }
        }
        if has(Program::Codex) {
            let more = if self.work.is_given() {
                ", also outside this folder"
            } else {
                ""
            };
            // A command that named no program has no Codex to leave out.
            let without = self.screen.claude_step().unwrap_or_else(|| {
                "To run without Codex, add --no-codex to the same command.".into()
            });
            text.push_str(&format!(
                "\nA Codex agent can read each file that your user can read{more}. What it reads can go to OpenAI and to the other agents.\nYour private AGENTS.md reaches it.\n{without}"
            ));
        }
    }

    fn reach(&self, call: impl Fn() -> Command) -> Step<Response> {
        let missing = self.ask_missing();
        reach(self.home, &self.stop, missing.as_deref(), call)
    }

    /// Send one call for each item at the same time, so that the process can save them with one
    /// flush of the disk. The replies have the order of the items.
    fn reach_all<T: Sync>(
        &self,
        items: &[T],
        call: impl Fn(&T) -> Command + Sync,
    ) -> Vec<Step<Response>> {
        let (home, stop, call) = (self.home, &*self.stop, &call);
        let missing = self.ask_missing();
        let missing = missing.as_deref();
        let mut replies = Vec::with_capacity(items.len());
        for group in items.chunks(GROUP) {
            thread::scope(|scope| {
                let calls: Vec<_> = group
                    .iter()
                    .map(|item| {
                        let send = move || reach(home, stop, missing, || call(item));
                        // Without a thread the call goes out from here.
                        thread::Builder::new()
                            .spawn_scoped(scope, send)
                            .map_err(|_| send())
                    })
                    .collect();
                replies.extend(calls.into_iter().map(|sent| {
                    match sent {
                        Ok(thread) => thread
                            .join()
                            .unwrap_or_else(|_| Err(Response::text(5, LOST))),
                        Err(reply) => reply,
                    }
                }));
            });
        }
        replies
    }

    fn join(&mut self) -> Step<()> {
        let families: Vec<_> = self.models.iter().map(Model::family).collect();
        for first in (0..self.seats.len()).step_by(GROUP) {
            self.go_on()?;
            let end = self.seats.len().min(first + GROUP);
            let replies = self.reach_all(&self.seats[first..end], |seat| Command::Join {
                word: seat.word.clone(),
                family: Some(families[seat.model].clone()),
            });
            for (i, reply) in (first..end).zip(replies) {
                let reply = reply?;
                match reply.exit {
                    // The first round finds a talk that ended.
                    0 | 3 | 6 => (),
                    2 => return Err(words_damaged(&self.talk)),
                    5 if reply.limit() == Some(Limit::Seat) => self.bar_full(i),
                    _ => return Err(reply),
                }
            }
        }
        Ok(())
    }

    fn due(&self) -> Step<Due> {
        let reply = self.reach(|| self.due_command())?;
        if reply.exit != 0 {
            return Err(reply);
        }
        parse(reply)
    }

    /// Begin a new act for each seat if the talk went on, or if an order came. An answer for an
    /// old one can not count.
    fn turn(&mut self, act: Act, order: u32) {
        let is_old = |seat: &&mut Seat| seat.act != act || seat.order != order;
        for seat in self.seats.iter_mut().filter(is_old) {
            if let Some(running) = seat.running.as_ref().filter(|_| seat.act != act) {
                running.halt.one.store(true, Ordering::Relaxed);
            }
            seat.act = act;
            seat.order = order;
            seat.tries = 0;
            seat.failed = 0;
            seat.faults = 0;
            seat.after = None;
            seat.reason = None;
            seat.silent = false;
            seat.told = false;
        }
    }

    /// Tell the hall which seats give no answer for this act, so that the step does not wait for
    /// them. Return true if a call went out. If a program is out of order and the step waits for
    /// it, this is the end of the runner, but only after the other seats had their time. `ask`
    /// goes on without such a seat if enough agents answered.
    fn say_silent(&mut self, due: &Due) -> Step<bool> {
        let at = At {
            run: due.run,
            step: due.step,
            lap: due.lap,
            order: due.order,
        };
        let programs = [
            (Program::Claude, self.health(Program::Claude, due)?),
            (Program::Codex, self.health(Program::Codex, due)?),
        ];
        let can_go_on = self.screen.is_ask() && due.can_go_on(self.all);
        let goes_on = due.asked.filter(|_| can_go_on);
        let mut sent = false;
        let mut waits = false;
        for &name in &due.seats {
            let Some(seat) = self.seats.get(index(name)) else {
                continue;
            };
            if !(seat.silent || seat.barred) || seat.told || seat.running.is_some() {
                continue;
            }
            let program = self.models[seat.model].tool.program;
            let works = programs
                .iter()
                .any(|(other, health)| *other == program && matches!(health, Health::Works));
            let broken = !seat.barred && seat.is_broken(self.retries) && !works;
            if broken && goes_on.is_none() {
                continue;
            }
            let Some(lock) = self.lock_ended(name, due)? else {
                waits = true;
                continue;
            };
            self.go_on()?;
            let reply = self.reach(|| Command::Silent {
                talk: self.talk.clone(),
                seat: name,
                at: Some(at),
                lead: Some(self.lead.clone()),
            })?;
            drop(lock);
            match reply.exit {
                // The talk can go on or end before this act. The next round sees it.
                0 | 3 | 6 => (),
                2 => return Err(words_damaged(&self.talk)),
                _ => return Err(reply),
            }
            self.seats[index(name)].told = true;
            sent = true;
            if let Some(asked) = goes_on.filter(|_| broken && reply.exit == 0) {
                self.say_goes_on(index(name), asked, due.is_later_round());
            }
        }
        let early = programs
            .iter()
            .any(|(_, health)| matches!(health, Health::Early));
        if sent || waits || early {
            return Ok(sent);
        }
        let broken: Vec<_> = programs
            .iter()
            .filter_map(|(program, health)| match health {
                Health::Broken(seats) => Some((*program, seats.as_slice())),
                _ => None,
            })
            .collect();
        let holds = |seat: &SeatId| due.holding.contains(seat);
        if broken.iter().any(|(_, seats)| seats.iter().any(holds)) {
            if self.screen.is_ask() {
                return Err(self.ask_stop(due, &broken));
            }
            return Err(self.out_of_order(&broken));
        }
        Ok(false)
    }

    /// Look at all due seats of one program together. Else the result would depend on the seat
    /// that fails first.
    fn health(&mut self, program: Program, due: &Due) -> Step<Health> {
        let seat = |name: &SeatId| self.seats.get(index(*name));
        let mut names = due.seats.clone();
        names.retain(|name| {
            seat(name)
                .is_some_and(|seat| !seat.barred && self.models[seat.model].tool.program == program)
        });
        names.sort_unstable();
        let mut seats = names.iter().filter_map(seat);
        if seats.any(|seat| seat.running.is_some() || !seat.silent) {
            return Ok(Health::Early);
        }
        let mut broken = names.clone();
        broken.retain(|name| seat(name).is_some_and(|seat| seat.is_broken(self.retries)));
        if broken.is_empty() {
            return Ok(Health::Works);
        }
        let all_broken = broken.len() == names.len();
        for name in names {
            // Another runner can have an agent for this seat.
            if self.lock_ended(name, due)?.is_none() {
                return Ok(Health::Early);
            }
        }
        Ok(if all_broken {
            Health::Broken(broken)
        } else {
            Health::Works
        })
    }

    fn out_of_order(&self, broken: &[(Program, &[SeatId])]) -> Response {
        let talk = &self.talk;
        let text = Self::broken_lines(broken);
        let (is_many, commands) = self.silent_commands(broken);
        let run = if is_many {
            "Run this command in a terminal for each of them"
        } else {
            "Run these commands in a terminal"
        };
        Response::text(
            1,
            format!(
                "{text}{talk} is open, and nothing saved is lost.
Repair the program, then run the same command again.
Or let the step go on without these seats. {run}, then run the same command again:
{commands}Without a terminal, add --lead and the lead word to each hall silent.
If too few other seats answered, hall silent ends the talk."
            ),
        )
    }

    /// One `hall silent` for each of these seats. For many seats, only the first one and true.
    fn silent_commands(&self, broken: &[(Program, &[SeatId])]) -> (bool, String) {
        let talk = &self.talk;
        let mut seats: Vec<_> = broken
            .iter()
            .flat_map(|&(_, seats)| seats.iter().copied())
            .collect();
        let is_many = seats.len() > FEW;
        if is_many {
            seats.truncate(1);
        }
        let commands = seats
            .iter()
            .map(|seat| format!("hall silent {talk} {seat}\n"))
            .collect();
        (is_many, commands)
    }

    /// Start agents for due seats. Return false if the cap stopped one of them.
    fn start_due(&mut self, due: &Due) -> Step<bool> {
        let mut order: Vec<_> = due
            .seats
            .iter()
            .map(|seat| (!due.holding.contains(seat), index(*seat)))
            .filter(|&(_, i)| i < self.seats.len())
            .collect();
        order.sort_unstable();
        let mut hang = None;
        let mut group = Vec::new();
        for (_, i) in order {
            if self.free_places() == 0 {
                break;
            }
            let seat = &self.seats[i];
            let waits = seat.after.is_some_and(|after| Instant::now() < after);
            if seat.silent || seat.barred || seat.running.is_some() || waits {
                continue;
            }
            self.go_on()?;
            let codex = self.models[seat.model].tool.program == Program::Codex;
            // Start the group before a Codex check can delay it.
            if codex && !self.start(std::mem::take(&mut group))? {
                return Ok(false);
            }
            let text = format!(
                "An agent of the earlier runner still works on {}.",
                self.agent_name(i)
            );
            let Some(lock) = self.lock(i, Some(text))? else {
                continue;
            };
            if codex {
                if !self.start_codex(i, lock, &mut hang)? {
                    return Ok(false);
                }
                continue;
            }
            group.push((i, lock));
            // At the cap one seat still asks, because it can owe nothing.
            let left = self.cap.saturating_sub(self.used).max(1);
            let is_full = group.len() == self.free_places() || group.len() as u64 >= left;
            if is_full && !self.start(std::mem::take(&mut group))? {
                return Ok(false);
            }
        }
        self.start(group)
    }

    fn free_places(&self) -> usize {
        let running = self.seats.iter().filter(|seat| seat.running.is_some());
        self.width.saturating_sub(running.count())
    }

    /// Take the lock of a seat that gets no more start. A process that still has it can be an
    /// agent of this seat, so the step waits.
    fn lock_ended(&mut self, name: SeatId, due: &Due) -> Step<Option<File>> {
        let text = due.holding.contains(&name).then(|| {
            let name = self.agent_name(index(name));
            format!("A program of an earlier start of {name} can still work, so the step waits.")
        });
        self.lock(index(name), text)
    }

    /// Take the lock of a seat. If another program has it, show `text`, but only one time.
    fn lock(&mut self, i: usize, text: Option<String>) -> Step<Option<File>> {
        let seat = &mut self.seats[i];
        let lock = seat_lock(self.home, &self.talk, &seat.name).map_err(offline)?;
        let own = seat.ended.is_some_and(|end| end.elapsed() < LOCK_MOMENT);
        if lock.is_some() {
            seat.waits = false;
        } else if let Some(text) = text.filter(|_| !own && !seat.waits) {
            seat.waits = true;
            if self.gets_line(i) {
                (self.show)(&text);
            }
        }
        Ok(lock)
    }

    /// Check Codex and start its seat alone. Return false if the cap stops it.
    /// The answers of other seats wait during a hang, so one hang counts for each Codex seat
    /// of the round.
    fn start_codex(&mut self, i: usize, lock: File, hang: &mut Option<String>) -> Step<bool> {
        let checked = match hang.take() {
            Some(reason) => Err(Unchecked::Hang(reason)),
            None => self.check_codex(),
        };
        match checked {
            Ok(true) => self.start(vec![(i, lock)]),
            Ok(false) => Ok(false),
            Err(Unchecked::End(end)) => Err(end),
            // Other seats can have agents that work, so only this seat loses a try.
            Err(Unchecked::Fault(reason)) => {
                self.fail(i, &reason, Cause::Program);
                Ok(true)
            }
            Err(Unchecked::Hang(reason)) => {
                self.fail(i, &reason, Cause::Program);
                *hang = Some(reason);
                Ok(true)
            }
        }
    }

    /// Start the agents of a group of seats, each with its lock. A seat with nothing to do gives
    /// its lock back. Return false if the cap stopped one of them.
    fn start(&mut self, group: Vec<(usize, File)>) -> Step<bool> {
        // The cards come after the locks, so they show what an earlier agent of a seat did. They
        // also come after the check, because that can take minutes of the step.
        let replies = self.reach_all(&group, |(i, _)| Command::Next {
            word: self.seats[*i].word.clone(),
            wait: false,
        });
        let mut tasks = Vec::with_capacity(group.len());
        for ((i, lock), reply) in group.into_iter().zip(replies) {
            let reply = reply?;
            if reply.limit() == Some(Limit::Seat) {
                self.bar_full(i);
                continue;
            }
            tasks.extend(self.task(reply)?.map(|task| (i, lock, task)));
        }
        let wanted = tasks.len();
        if wanted == 0 {
            return Ok(true);
        }
        let saved = self.count_starts(wanted)?;
        for (n, (i, lock, task)) in tasks.into_iter().take(saved).enumerate() {
            if let Err(stopped) = self.go_on() {
                self.count.take_back(saved - n).map_err(offline)?;
                return Err(stopped);
            }
            #[cfg(debug_assertions)]
            {
                self.seats[i].start = self.used - (saved - n - 1) as u64;
            }
            self.launch(i, lock, task)?;
            #[cfg(debug_assertions)]
            if n == 0 && saved > 1 {
                self.hold_first_start();
            }
        }
        Ok(saved == wanted)
    }

    /// Let a test stop or kill this runner after the first launch of a group.
    #[cfg(debug_assertions)]
    fn hold_first_start(&self) {
        if let Some(time) = test_time("HALL_TEST_HOLD_FIRST_START_MS") {
            let end = Instant::now() + time.min(END_TIME);
            while !self.is_stopped() && Instant::now() < end {
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    /// Read the card of a seat. Nothing if the seat has nothing to do.
    fn task(&self, reply: Response) -> Step<Option<Task>> {
        match reply.exit {
            0 if reply.data.is_some() => (),
            0 | 3 | 4 | 6 => return Ok(None),
            2 => return Err(words_damaged(&self.talk)),
            _ => return Err(reply),
        }
        let text = reply.text.clone();
        let card: Card = parse(reply)?;
        let (Some(code), true, left @ 1..) = (card.code, card.due, card.left) else {
            return Ok(None);
        };
        Ok(Some(Task { text, code, left }))
    }

    fn launch(&mut self, i: usize, lock: File, task: Task) -> Step<()> {
        let Task {
            mut text,
            code,
            left,
        } = task;
        let seat = &mut self.seats[i];
        if let Some(reason) = &seat.reason {
            write!(
                text,
                "\nThe last answer of this seat was refused.\n{reason}\nWrite a new answer in the answer form.\n"
            )
            .map_err(|_| Response::text(1, "The hall could not write a card."))?;
        }
        let Model { tool, name } = &self.models[seat.model];
        let launch = Launch {
            tool,
            args: tool
                .program
                .args(name, &self.work.path, self.work.is_given()),
            dir: &self.work.path,
            card: text,
            time: agent_time().min(Duration::from_secs(left)),
            form: Form::Agent(tool.program),
        };
        let halt = Halt {
            all: self.stop.clone(),
            ..Halt::default()
        };
        let send = self.send.clone();
        let started = seat::start(launch, Some(lock), halt.clone(), move |report| {
            // After the end of the runner nobody waits for the report.
            drop(send.send(Event::Ended(i, report)));
        });
        if let Ok(lock) = started {
            seat.running = Some(Running {
                act: seat.act,
                order: seat.order,
                code,
                halt,
                lock,
            });
        } else {
            self.fail(i, NO_START, Cause::Program);
        }
        Ok(())
    }

    /// Save the starts of a group before they happen. Return how many of them the cap permits.
    fn count_starts(&mut self, wanted: usize) -> Step<usize> {
        self.go_on()?;
        let (saved, used) = self.count.add(wanted, self.cap).map_err(offline)?;
        self.used = used;
        Ok(saved)
    }

    fn at_cap(&self) -> Response {
        let more = self.cap.max(self.used) + 3 * self.all as u64;
        Response::text(
            1,
            format!(
                "The runner reached its cap of starts ({}). Run the same command with --starts {}.",
                self.cap,
                more.min(MAX_STARTS)
            ),
        )
    }

    /// Start one program and wait for its end. Nothing if it did not start.
    fn once(&mut self, model: usize, launch: Launch<'_>) -> Step<Option<Report>> {
        let limit = launch.time + END_TIME;
        let is_agent = matches!(launch.form, Form::Agent(_));
        let halt = Halt {
            all: self.stop.clone(),
            ..Halt::default()
        };
        let (send, receive) = mpsc::channel();
        let started = seat::start(launch, None, halt, move |report| {
            drop(send.send(report));
        });
        let report = started.ok().and_then(|_| receive.recv_timeout(limit).ok());
        // A stop drops the report, but not its numbers.
        if let Some(report) = &report {
            self.totals[model].add(report);
        }
        if self.is_stopped() && is_agent && report.is_some() {
            self.ended += 1;
        }
        self.go_on()?;
        Ok(report)
    }

    fn wait(&mut self) -> Step<()> {
        let event = match self.receive.recv_timeout(ROUND) {
            Ok(event) => event,
            Err(RecvTimeoutError::Timeout) => return Ok(()),
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Response::text(1, "The runner lost its agents."));
            }
        };
        self.save_ended(event)?;
        self.go_on()
    }

    fn save_ended(&mut self, mut event: Event) -> Step<()> {
        let mut group = Vec::new();
        // Each seat has at most one event, and there is one for a stop.
        for _ in 0..=self.seats.len() {
            let Event::Ended(i, report) = event else {
                self.saw_stop = true;
                self.stop.store(true, Ordering::Relaxed);
                break;
            };
            group.extend(self.end(i, report));
            let Ok(next) = self.receive.try_recv() else {
                break;
            };
            event = next;
        }
        // The answers that came before a stop still go out.
        self.say(group)
    }

    /// Take the end of an agent. Return its answer, if it goes to the hall.
    fn end(&mut self, i: usize, report: Report) -> Option<Ready> {
        let seat = &mut self.seats[i];
        let running = seat.running.take()?;
        seat.ended = Some(Instant::now());
        self.totals[seat.model].add(&report);
        let act = seat.act;
        // The line of a failed try does not repeat an error that a note has.
        let notes = if !self.screen.person() && (self.details || report.result.is_err()) {
            report.notes.as_slice()
        } else {
            &[]
        };
        for note in notes {
            match note {
                Some(text) if self.screen.is_ask() => {
                    self.line(i, &format!("Codex reported:\n{}", rows(text, true)))
                }
                Some(text) => self.line(i, &format!("Codex reported: {text}")),
                None => self.line(i, "Codex reported an error."),
            }
        }
        self.check_tool(i, &report);
        if running.act != act {
            return None;
        }
        // An agent that started before the newest order takes no try of this order.
        let old = running.order != self.seats[i].order;
        if let Some((cause, reason)) = fault(&report) {
            if old {
                self.detail(i, OUTDATED);
            } else {
                let reason = self.quoted_fault(&report, &reason);
                self.fail(i, &reason, cause);
            }
            return None;
        }
        match &report.result {
            Ok(answer) if answer.len() <= ANSWER_CAP => {
                return Some(Ready {
                    seat: i,
                    running,
                    answer: answer.clone(),
                    report,
                    old,
                });
            }
            Ok(_) if old => self.detail(i, OUTDATED),
            Ok(_) => {
                #[cfg(debug_assertions)]
                if let Ok(answer) = &report.result {
                    self.keep(i, answer);
                }
                self.refuse(i, AnswerError::TooBig.to_string());
            }
            Err(_) => (),
        }
        None
    }

    /// Show every such seat, even after the step ends or the runner gets a stop.
    fn check_tool(&mut self, i: usize, report: &Report) {
        if let Err(Failure::Event(kind)) = &report.result {
            self.seats[i].barred = true;
            self.seat_line(
                i,
                &format!(
                    "The hall ended this agent, because it reported{}. The hall does not permit that. This seat gets no more start in this run.",
                    label(kind)
                ),
            );
        }
    }

    /// Send a group of answers. A lost one does not keep the others from their lines.
    fn say(&mut self, group: Vec<Ready>) -> Step<()> {
        let replies = self.reach_all(&group, |ready| Command::Say {
            code: ready.running.code.clone(),
            head: Vec::new(),
            body: ready.answer.clone(),
        });
        let mut result = Ok(());
        for (mut ready, reply) in group.into_iter().zip(replies) {
            let lock = ready.running.lock.take();
            let said = reply.and_then(|reply| self.take_receipt(&ready, reply));
            // Only now can another runner take the seat.
            drop(lock);
            result = result.and(said);
        }
        result
    }

    fn take_receipt(&mut self, ready: &Ready, reply: Response) -> Step<()> {
        let i = ready.seat;
        match reply.exit {
            0 => {
                self.seats[i].silent = true;
                let entry = reply
                    .data
                    .and_then(|data| data["entry"].as_u64())
                    .map(|entry| format!(" as e{entry}"))
                    .unwrap_or_default();
                let mut used = Total::default();
                used.add(&ready.report);
                let time = ready.report.time.as_secs();
                self.detail(i, &format!("Saved{entry}. {time} s, {}.", used.text()));
            }
            2 if !ready.old => {
                #[cfg(debug_assertions)]
                self.keep(i, &ready.answer);
                self.refuse(i, reply.text);
            }
            3 | 6 => {
                self.seats[i].silent = true;
                self.detail(i, "The step closed before this answer. It does not count.");
            }
            2 | 4 => self.detail(i, OUTDATED),
            _ => match reply.limit() {
                Some(Limit::Seat) => self.bar_full(i),
                Some(Limit::Talk) => return Err(reply),
                None => return Err(Response::text(5, LOST)),
            },
        }
        Ok(())
    }

    fn bar_full(&mut self, i: usize) {
        self.seats[i].barred = true;
        self.seat_line(
            i,
            "This seat has reached its limit of rows. It gives no more answers.",
        );
    }

    fn refuse(&mut self, i: usize, reason: String) {
        // The next lines tell only the agent what to write.
        let cause = reason.lines().next().unwrap_or_default();
        self.fail(
            i,
            &format!("The hall refused the answer. {cause}"),
            Cause::Refused,
        );
        self.seats[i].reason = Some(reason);
    }

    /// Keep a refused answer for a test, in a new private file of the folder that the test gave.
    /// A release has no such code, because an answer can hold a sealed text or a word.
    #[cfg(debug_assertions)]
    fn keep(&mut self, i: usize, answer: &str) {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;

        let Some(dir) = std::env::var_os("HALL_TEST_REFUSED") else {
            return;
        };
        let seat = &self.seats[i];
        let path = std::path::Path::new(&dir).join(format!("{}-{}.txt", seat.name, seat.start));
        let kept = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .and_then(|mut file| file.write_all(answer.as_bytes()));
        if kept.is_err() {
            self.line(i, "The hall could not keep the refused answer.");
        }
    }

    fn fail(&mut self, i: usize, reason: &str, cause: Cause) {
        let most = self.retries + 1;
        // A person can repair a program, but not an answer.
        let shown = self.details || !matches!(cause, Cause::Refused);
        let seat = &mut self.seats[i];
        seat.tries += 1;
        if matches!(cause, Cause::Program | Cause::Output) {
            seat.after = Some(Instant::now() + pause(seat.failed));
            seat.failed += 1;
        }
        if matches!(cause, Cause::Program | Cause::Reported) {
            seat.faults += 1;
        }
        seat.silent = seat.tries >= most;
        let (tries, silent) = (seat.tries, seat.silent);
        let broken = seat.is_broken(self.retries);
        if !shown {
            return;
        }
        if self.screen.person() {
            if silent {
                self.person_failure(i, tries, reason);
            }
            return;
        }
        self.line(i, &format!("Try {tries} of {most} failed. {reason}"));
        if broken {
            self.line(i, "This seat has no try left in this step.");
        } else if silent {
            self.line(i, "This seat gives no answer in this step.");
        }
    }

    /// A line that only a runner with `--details` shows.
    fn detail(&mut self, i: usize, text: &str) {
        if self.details {
            self.line(i, text);
        }
    }

    /// Without `--details` only the first few seats of a step get lines, and one line stands for
    /// the others. Else a fault of a program fills the screen of a large talk.
    fn gets_line(&mut self, i: usize) -> bool {
        let act = self.seats[i].act;
        if self.lines.act != act {
            self.lines = Lines {
                act,
                ..Lines::default()
            };
        }
        let lines = &mut self.lines;
        if self.details || lines.seats.contains(&i) {
            return true;
        }
        if lines.seats.len() < FEW {
            lines.seats.push(i);
            return true;
        }
        if !lines.is_full {
            lines.is_full = true;
            (self.show)(
                "More seats have such lines in this step. Add --details to the same command to see them.",
            );
        }
        false
    }

    fn line(&mut self, i: usize, text: &str) {
        if self.gets_line(i) {
            self.seat_line(i, text);
        }
    }

    fn seat_line(&mut self, i: usize, text: &str) {
        if self.screen.person() {
            (self.show)(&format!("Agent {}: {text}", i + 1));
        } else {
            let seat = &self.seats[i];
            let model = self.models[seat.model].label();
            (self.show)(&format!("{} {model}: {text}", seat.name));
        }
    }

    /// End all agents of this runner and wait until they are gone. Return their number.
    fn end_agents(&mut self) -> usize {
        if self.is_stopped()
            && !self.saw_stop
            && let Ok(event) = self.receive.try_recv()
        {
            // The stop is already in the queue. Do not wait for reports that came after it.
            drop(self.save_ended(event));
        }
        let mut running = 0;
        for seat in &self.seats {
            if let Some(agent) = &seat.running {
                agent.halt.one.store(true, Ordering::Relaxed);
                running += 1;
            }
        }
        let end = Instant::now() + END_TIME;
        let mut left = running;
        while left > 0 {
            let time = end.saturating_duration_since(Instant::now());
            match self.receive.recv_timeout(time) {
                Ok(Event::Ended(i, report)) => {
                    self.check_tool(i, &report);
                    self.totals[self.seats[i].model].add(&report);
                    self.seats[i].running = None;
                    left -= 1;
                }
                Ok(Event::Stop) => (),
                Err(_) => break,
            }
        }
        running
    }

    /// Read the saved number of starts again, and count those that are not in the totals. All
    /// runners of this talk add to the saved number.
    fn missing(&mut self) -> Result<u64, Error> {
        self.used = self.count.read()?;
        let reports: u64 = self.totals.iter().map(|total| total.reports).sum();
        Ok(self.used.saturating_sub(reports))
    }

    fn show_totals(&mut self, missing: &Result<u64, Error>) {
        let mut text = format!("Starts: {} of {}.", self.used, self.cap);
        for (model, total) in self.models.iter().zip(&self.totals) {
            text.push_str(&format!("\n{}: {}.", model.label(), total.text()));
        }
        let mut all = Total::default();
        for total in &self.totals {
            all.join(total);
        }
        text.push_str(&format!("\nTotal: {}.", all.text()));
        let no_price: Vec<_> = self
            .models
            .iter()
            .zip(&self.totals)
            .filter(|(_, total)| total.reports > 0 && total.price.is_none())
            .map(|(model, _)| model.label())
            .collect();
        if all.price.is_some() && !no_price.is_empty() {
            text.push_str(&format!(
                " The price does not include {}.",
                no_price.join(", ")
            ));
        }
        if self.screen.is_ask() {
            self.log_estimate(&mut text);
        }
        match missing {
            Ok(0) => (),
            Ok(1) => text.push_str(
                "\nNot in these totals: 1 start. Another runner made it, its agent gave no token count, \
                 or a crash left it counted without an agent.",
            ),
            Ok(n) => text.push_str(&format!(
                "\nNot in these totals: {n} starts. Another runner made them, their agents gave no token count, \
                 or a crash left them counted without agents."
            )),
            Err(error) => text.push_str(&format!("\nStarts can be absent from these totals. {error}")),
        }
        (self.show)(&text);
    }

    /// `missing` is absent if the hall could not read the number of starts.
    fn data(&self, missing: Option<u64>) -> serde_json::Value {
        let models: Vec<_> = self
            .models
            .iter()
            .zip(&self.totals)
            .map(|(model, total)| {
                json!({
                    "program": model.tool.program.name(),
                    "model": model.name,
                    "tokens": total.tokens,
                    "price": total.price,
                })
            })
            .collect();
        let mut data = json!({
            "talk": self.talk,
            "starts": self.used,
            "cap": self.cap,
            "models": models,
            "not_in_totals": missing,
        });
        if let Some(pays) = self.screen.pays() {
            data["pays"] = pays
                .iter()
                .map(|pays| (pays.program.name().to_owned(), pays.line.into()))
                .collect::<serde_json::Map<_, _>>()
                .into();
        }
        data
    }
}

fn parse<T: serde::de::DeserializeOwned>(reply: Response) -> Step<T> {
    reply
        .data
        .and_then(|data| serde_json::from_value(data).ok())
        .ok_or_else(|| Response::text(5, crate::wire::INCOMPATIBLE))
}

/// Why a program gave nothing that the hall can use. Nothing for an answer, for an end by the
/// hall, and for an event that the hall does not permit.
fn fault(report: &Report) -> Option<(Cause, String)> {
    let reported = report
        .error
        .as_ref()
        .map_or_else(String::new, |text| format!(" It reported: {text}"));
    let no_answer = if report.reported {
        Cause::Reported
    } else {
        Cause::Silent
    };
    match &report.result {
        Err(Failure::Time) => {
            let time = report.time.as_secs();
            Some((
                no_answer,
                format!("It reached its time limit after {time} s.{reported}"),
            ))
        }
        Err(Failure::Empty) => Some((no_answer, format!("It gave no answer.{reported}"))),
        Err(Failure::Size) => Some((Cause::Output, "Its output was too long.".into())),
        Err(Failure::Program(reason)) => Some((Cause::Program, reason.clone())),
        Ok(_) | Err(Failure::Halted | Failure::Event(_)) => None,
    }
}

/// Watch for Ctrl-C, a closed window and an end from outside.
fn watch_signals(stop: Arc<AtomicBool>, send: Sender<Event>) -> std::io::Result<()> {
    let (ready, is_ready) = mpsc::channel();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    thread::Builder::new().spawn(move || {
        runtime.block_on(async {
            let signals = (|| {
                std::io::Result::Ok((
                    signal(SignalKind::interrupt())?,
                    signal(SignalKind::hangup())?,
                    signal(SignalKind::terminate())?,
                ))
            })();
            let (mut interrupt, mut hangup, mut terminate) = match signals {
                Ok(signals) => signals,
                Err(error) => return drop(ready.send(Err(error))),
            };
            drop(ready.send(Ok(())));
            tokio::select! {
                _ = interrupt.recv() => (),
                _ = hangup.recv() => (),
                _ = terminate.recv() => (),
            }
            // The event comes first, so no ended agent is counted before it.
            drop(send.send(Event::Stop));
            stop.store(true, Ordering::Relaxed);
        });
    })?;
    is_ready
        .recv()
        .unwrap_or_else(|_| Err(std::io::ErrorKind::Other.into()))
}

#[cfg(test)]
mod tests;
