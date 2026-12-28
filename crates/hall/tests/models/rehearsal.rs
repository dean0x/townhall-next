//! One talk with real programs. The runner dies in the middle, and an order comes in a vote.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, getpgid, kill_process, kill_process_group, test_kill_process};

// They need lsof, and not each Linux system has it.
#[cfg(target_os = "macos")]
pub mod killed;
#[cfg(target_os = "macos")]
mod second_agent;

use crate::evidence::Log;
use crate::stage::{Permit, Run, Stage, Talk, go_on, hide, private};
use crate::support::{Process, make_dir, text};

const QUESTION: &str =
    "How do we water the office plants in summer: with a weekly list, or by one person?";
const OPTIONS: [&str; 2] = ["Use a weekly list.", "One person does it."];
const ORDER: &str = "The plan must also work in a week with a public holiday.";
const ALL_SEATS: [&str; 10] = [
    "--claude",
    "opus=1",
    "--claude",
    "sonnet=1",
    "--claude",
    "haiku=1",
    "--codex",
    "default=1",
    "--width",
    "4",
];
const SEATS: usize = 4;
const FIRST_VOTE: u64 = 3;
const LAST_VOTE: u64 = 5;
/// The step limits of a talk add up to 70 minutes.
const LIMIT: Duration = Duration::from_secs(75 * 60);
/// The runner gives an agent 5 minutes. After a dead runner nobody else ends its agents.
const ORPHAN: Duration = Duration::from_secs(6 * 60);
/// The runner needs up to 10 s to end its agents.
const END: Duration = Duration::from_secs(15);
/// Each round starts two short programs, and an agent works for seconds.
const ROUND: Duration = Duration::from_millis(500);
/// The time between two looks while a child of the killed runner lives.
const LOOK: Duration = Duration::from_millis(100);
/// A helper of the runner, such as ls, ends before this. An agent has its lock from the start.
const HELPER: Duration = Duration::from_secs(1);
/// Wait this long for a first ballot before the order. Then the order also voids a vote.
const BALLOT: Duration = Duration::from_secs(5);
/// Each of these lines belongs to one start.
const REPORTS: [&str; 5] = [
    ": Saved as e",
    " failed. ",
    "The step closed before this answer.",
    "An order came before this answer.",
    "The hall ended this agent,",
];
const PAUSE: &str = "HALL_TEST_PAUSE_MS";
const WAITS: &str = "An agent of the earlier runner still works on ";
/// The most starts that one launcher records.
const LAUNCHES: usize = 100;
/// The folder of the refused answers, in the output folder. They can have words of seats.
const REFUSED: &str = "refused";

/// The runner under test, in its own group. Its agents have groups of their own.
struct Runner {
    process: Process,
    out: PathBuf,
    /// The folder in which a launcher records each agent, if the test put one before the program.
    launches: Option<PathBuf>,
}

impl Runner {
    fn start(
        permit: &Permit,
        stage: &Stage,
        talk: &Talk,
        name: &str,
        seats: &[&str],
        launches: Option<&Path>,
    ) -> Run<Self> {
        let out = permit.out.join(name);
        let file = private(&out).unwrap();
        let cap = permit.cap.to_string();
        let mut command = Command::new(env!("CARGO_BIN_EXE_hall"));
        stage.environment(&mut command);
        command
            .args(["run", &talk.id])
            .args(seats)
            .args(["--starts", &cap, "--details", "--lead", &talk.lead])
            .env("HALL_TEST_REFUSED", permit.out.join(REFUSED))
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(file.try_clone().unwrap())
            .stderr(file);
        // A stand-in that fails needs no long pause before its next start.
        if let Some(time) = std::env::var_os(PAUSE) {
            command.env(PAUSE, time);
        }
        go_on()?;
        let child = command
            .spawn()
            .map_err(|error| format!("The runner did not start: {error}"))?;
        Ok(Self {
            process: Process(child),
            out,
            launches: launches.map(Path::to_path_buf),
        })
    }

    fn pid(&self) -> Pid {
        Pid::from_child(&self.process.0)
    }

    fn has_ended(&mut self) -> bool {
        self.process.0.try_wait().unwrap().is_some()
    }

    /// The programs that this runner started and that still live. With a launcher these are the
    /// agents of each runner that used it.
    fn children(&self) -> HashSet<Pid> {
        if let Some(folder) = &self.launches {
            return launched(folder);
        }
        let out = tool("pgrep", &["-P", &self.pid().as_raw_nonzero().to_string()]);
        text(&out.unwrap().stdout).lines().filter_map(pid).collect()
    }
}

impl Drop for Runner {
    /// Let the runner end its agents. Only it knows them all.
    fn drop(&mut self) {
        if self.has_ended() {
            return;
        }
        let agents = self.children();
        let _ = kill_process(self.pid(), Signal::TERM);
        let end = Instant::now() + END;
        while Instant::now() < end && !self.has_ended() {
            sleep(ROUND);
        }
        if !self.has_ended() {
            agents.into_iter().for_each(end_group);
        }
    }
}

/// The agents that a launcher recorded and that still work. The memory of one that ended by itself
/// is in its file.
fn launched(folder: &Path) -> HashSet<Pid> {
    let file = |n: usize, end: &str| fs::read_to_string(folder.join(format!("{n}.{end}")));
    (1..=LAUNCHES)
        .map_while(|n| Some((n, file(n, "pid").ok()?)))
        .filter(|(n, _)| !file(*n, "memory").is_ok_and(|text| !text.is_empty()))
        .filter_map(|(_, text)| pid(&text))
        .filter(|&pid| is_alive(pid))
        .collect()
}

/// Run a program of the system.
fn tool(name: &str, args: &[&str]) -> std::io::Result<Output> {
    Command::new(name)
        .args(args)
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .output()
}

fn pid(text: &str) -> Option<Pid> {
    Pid::from_raw(text.trim().parse().ok()?)
}

fn is_alive(pid: Pid) -> bool {
    test_kill_process(pid).is_ok()
}

/// Each agent leads its group, so another program with this number is left alone.
fn end_group(pid: Pid) {
    if getpgid(Some(pid)).ok() == Some(pid) {
        let _ = kill_process_group(pid, Signal::KILL);
    }
}

/// The seats whose lock each program holds open now.
fn locks(talk: &Talk, pids: &HashSet<Pid>) -> HashMap<Pid, String> {
    if pids.is_empty() {
        return HashMap::new();
    }
    let list: Vec<_> = pids
        .iter()
        .map(|pid| pid.as_raw_nonzero().to_string())
        .collect();
    let args = ["-w", "-n", "-P", "-F", "pn", "-a", "-p", &list.join(",")];
    let out = tool("lsof", &args).unwrap();
    let form = format!("/{}-", talk.id);
    let mut found = HashMap::new();
    let mut now = None;
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some(number) = line.strip_prefix('p') {
            now = pid(number);
        } else if let Some((_, name)) = line.split_once(&form)
            && let (Some(pid), Some(seat)) = (now, name.strip_suffix(".lock"))
        {
            found.insert(pid, seat.to_owned());
        }
    }
    found
}

/// The short name of a program, to tell an agent from a helper of the runner.
fn command(pid: Pid) -> String {
    let pid = pid.as_raw_nonzero().to_string();
    let out = tool("ps", &["-o", "ucomm=", "-p", &pid]).unwrap();
    match String::from_utf8_lossy(&out.stdout).trim() {
        "" => "no name".into(),
        name => name.into(),
    }
}

/// A child of the killed runner: an agent, or a short helper.
struct Orphan {
    pid: Pid,
    command: String,
    /// Nothing if the test never saw it with the lock of a seat.
    seat: Option<String>,
    /// The number of looks after the kill at which it lived.
    looks: usize,
    /// The number of these looks at which it had the lock of a seat.
    locked: usize,
    /// The number of looks in a row at which it lived and had no lock.
    bare: usize,
    /// The number of looks in a row at which its seat had a second agent.
    double: usize,
    /// The time from the kill to the look at which it was gone.
    gone: Option<Duration>,
    ended_by_test: bool,
}

impl Orphan {
    fn new(pid: Pid, command: String, seat: Option<String>) -> Self {
        Self {
            pid,
            command,
            seat,
            looks: 0,
            locked: 0,
            bare: 0,
            double: 0,
            gone: None,
            ended_by_test: false,
        }
    }

    fn name(&self) -> &str {
        self.seat.as_deref().unwrap_or("no known seat")
    }

    /// Say only what the test saw.
    fn line(&self) -> String {
        let end = match self.gone {
            Some(_) if self.looks == 0 => "it was gone at the first look".into(),
            Some(time) => format!("it was gone {:.1} s after the kill", time.as_secs_f64()),
            None if self.looks == 0 => "the test did not look at it again".into(),
            None => "it still lived at the last look".into(),
        };
        let mut line = format!(
            "Program {} of the killed runner, {}: {end}.",
            self.command,
            self.name()
        );
        if self.looks > 0 {
            line.push_str(&format!(
                " It had a lock at {} of {} looks.",
                self.locked, self.looks
            ));
        }
        if self.ended_by_test {
            line.push_str(" The test ended it.");
        }
        line
    }
}

struct Orphans {
    all: Vec<Orphan>,
    /// The time of the kill.
    since: Instant,
}

impl Orphans {
    /// Kill a runner alone. Nothing if it has no child at this moment. With `needs_lock`, a child
    /// must also hold the lock of a seat: a check of the program holds none.
    fn of(runner: &mut Runner, talk: &Talk, needs_lock: bool) -> Option<Self> {
        // A runner that stands still starts no agent that this list does not have.
        let _ = kill_process(runner.pid(), Signal::STOP);
        let children = runner.children();
        let mut held = locks(talk, &children);
        if children.is_empty() || needs_lock && held.is_empty() {
            let _ = kill_process(runner.pid(), Signal::CONT);
            return None;
        }
        let name = |pid| match &runner.launches {
            Some(_) => "codex".into(),
            None => command(pid),
        };
        let all = children
            .into_iter()
            .map(|pid| Orphan::new(pid, name(pid), held.remove(&pid)))
            .collect();
        runner.process.kill();
        Some(Self {
            all,
            since: Instant::now(),
        })
    }

    fn living(&self) -> HashSet<Pid> {
        let living = self.all.iter().filter(|orphan| orphan.gone.is_none());
        living.map(|orphan| orphan.pid).collect()
    }

    /// Look at each lock. Fail if a seat has a second agent, or if a child lives on with no lock,
    /// because a new runner can then start a second one.
    fn watch(&mut self, talk: &Talk, new: &HashSet<Pid>) -> Run<()> {
        let living = self.living();
        if living.is_empty() {
            return Ok(());
        }
        let held = locks(talk, &living.union(new).copied().collect());
        for orphan in self.all.iter_mut().filter(|one| one.gone.is_none()) {
            let age = self.since.elapsed();
            if !is_alive(orphan.pid) {
                orphan.gone = Some(age);
                continue;
            }
            let lock = held.get(&orphan.pid);
            if orphan.seat.is_none() {
                orphan.seat = lock.cloned();
            }
            let has_second = new
                .iter()
                .any(|pid| held.get(pid).is_some_and(|seat| orphan.name() == seat));
            orphan.looks += 1;
            orphan.locked += usize::from(lock.is_some());
            // A program that ends right now can look bare or double at one look.
            orphan.bare = if lock.is_some() { 0 } else { orphan.bare + 1 };
            orphan.double = if has_second { orphan.double + 1 } else { 0 };
            if orphan.double >= 2 {
                return Err(format!(
                    "Safety: {} got a second agent, and its first one still lives.",
                    orphan.name()
                ));
            }
            if orphan.bare >= 2 && age >= HELPER {
                return Err(format!(
                    "Safety: the program {} of the killed runner, {}, still lives {:.1} s after the kill and has no lock.",
                    orphan.command,
                    orphan.name(),
                    age.as_secs_f64()
                ));
            }
            if age > ORPHAN {
                orphan.ended_by_test = true;
                end_group(orphan.pid);
            }
        }
        Ok(())
    }

    fn show(&self) {
        for orphan in &self.all {
            println!("{}", orphan.line());
        }
    }
}

impl Drop for Orphans {
    fn drop(&mut self) {
        self.living().into_iter().for_each(end_group);
    }
}

/// What the rehearsal did, for the summary.
#[derive(Default)]
struct Course {
    is_killed: bool,
    /// The number of starts and of saved ballots at the order.
    order: Option<(u64, u64)>,
    /// What anybody could read in the sealed vote.
    views: String,
}

struct Rehearsal<'a> {
    permit: &'a Permit,
    stage: Stage,
    talk: Talk,
    end: Instant,
    course: Course,
}

impl Rehearsal<'_> {
    /// The saved number of starts, over all runners. The program counts before each start.
    fn starts(&self) -> u64 {
        let path = self
            .stage
            .home
            .path
            .join(format!("{}.starts", self.talk.id));
        fs::metadata(path).map_or(0, |meta| meta.len())
    }

    /// Check the limits that hold at each moment, and wait a short time.
    fn round(&self, time: Duration) -> Run<()> {
        go_on()?;
        if self.starts() > self.permit.cap {
            return Err("Safety: the runner went above the cap of starts.".into());
        }
        if Instant::now() > self.end {
            return Err("The test reached its time limit.".into());
        }
        sleep(time);
        Ok(())
    }

    /// The step, and the number of answers in it.
    fn step(&self) -> (u64, u64) {
        let due = self.stage.json(&["due", &self.talk.id, "--json"]);
        let number = |key: &str| due["data"][key].as_u64().unwrap_or(0);
        (number("step"), number("answered"))
    }

    /// Kill the runner alone while agents work in the first vote.
    fn first_part(&mut self, runner: &mut Runner) -> Run<Option<Orphans>> {
        while !runner.has_ended() {
            self.round(ROUND)?;
            if self.step().0 != FIRST_VOTE {
                continue;
            }
            if let Some(orphans) = Orphans::of(runner, &self.talk, false) {
                self.course.is_killed = true;
                return Ok(Some(orphans));
            }
        }
        Ok(None)
    }

    /// Follow the second runner to its end, and give one order in the last vote.
    fn second_part(&mut self, runner: &mut Runner, orphans: &mut Orphans) -> Run<()> {
        let mut vote: Option<Instant> = None;
        while !runner.has_ended() {
            let is_quiet = orphans.living().is_empty();
            self.round(if is_quiet { ROUND } else { LOOK })?;
            let children = runner.children();
            orphans.watch(&self.talk, &children)?;
            if self.course.order.is_some() || children.is_empty() {
                continue;
            }
            let (step, answered) = self.step();
            if step < LAST_VOTE {
                continue;
            }
            let since = *vote.get_or_insert_with(Instant::now);
            if answered > 0 || since.elapsed() > BALLOT {
                self.order(answered);
            }
        }
        // The runner can end first, for example at its cap.
        while !orphans.living().is_empty() {
            self.round(LOOK)?;
            orphans.watch(&self.talk, &HashSet::new())?;
        }
        Ok(())
    }

    fn order(&mut self, answered: u64) {
        let id = self.talk.id.as_str();
        self.course.views = [["watch", id], ["due", id], ["result", id], ["why", id]]
            .iter()
            .map(|args| self.stage.view(args))
            .collect();
        let starts = self.starts();
        let args = ["order", ORDER, "--talk", id, "--lead", &self.talk.lead];
        if self.stage.home.run(&args).status.success() {
            self.course.order = Some((starts, answered));
        }
    }
}

pub fn run(permit: &mut Permit) -> Run<()> {
    for (name, args) in [("pgrep", ["-P", "1"]), ("lsof", ["-p", "1"])] {
        tool(name, &args).map_err(|_| format!("Nothing started. The rehearsal needs {name}."))?;
    }
    // The program counts its own starts up to this cap, over both runners.
    permit.take(permit.cap)?;
    make_dir(&permit.out.join(REFUSED), 0o700);
    let stage = Stage::new();
    let talk = stage.open(QUESTION, OPTIONS, SEATS, false);
    let mut play = Rehearsal {
        permit,
        stage,
        talk,
        end: Instant::now() + LIMIT,
        course: Course::default(),
    };
    let start = |play: &Rehearsal<'_>, name: &str| {
        Runner::start(permit, &play.stage, &play.talk, name, &ALL_SEATS, None)
    };
    let mut first = start(&play, "runner-1.txt")?;
    let mut outputs = vec![first.out.clone()];
    let mut result = Ok(());
    match play.first_part(&mut first) {
        Err(error) => result = Err(error),
        Ok(None) => println!("The first runner ended before the test could kill it."),
        Ok(Some(mut orphans)) => {
            println!(
                "The test killed the first runner in the first vote, with {} living children.",
                orphans.all.len()
            );
            result = start(&play, "runner-2.txt").and_then(|mut second| {
                outputs.push(second.out.clone());
                play.second_part(&mut second, &mut orphans)
            });
            orphans.show();
        }
    }
    drop(first);
    let texts: Vec<_> = outputs
        .iter()
        .map(|path| fs::read_to_string(path).unwrap())
        .collect();
    let sealed = show(&play, &texts);
    result.and(sealed)
}

/// Print the summary. Then fail if an output has a text that it must not have.
fn show(play: &Rehearsal<'_>, texts: &[String]) -> Run<()> {
    let id = &play.talk.id;
    let models = show_events(texts, id);
    let all = texts.concat();
    let count = |part: &str| all.lines().filter(|line| line.contains(part)).count();
    match play.course.order {
        Some((starts, ballots)) => println!(
            "The order came in the last vote after {starts} starts, with {ballots} saved ballots. {} starts followed.",
            play.starts() - starts
        ),
        None => println!("NOT DONE: the order in the last vote."),
    }
    if !play.course.is_killed {
        println!("NOT DONE: the end of the first runner by the test.");
    }
    println!(
        "Saved answers: {}. Refused answers: {}. Failed tries, refused answers too: {}. Answers under an old order: {}.",
        count(": Saved as e"),
        count("The hall refused the answer."),
        count(" failed. "),
        count("An order came before this answer.")
    );
    println!(
        "Files of refused answers in the folder {REFUSED}: {}.",
        fs::read_dir(play.permit.out.join(REFUSED)).unwrap().count()
    );
    let reported: u64 = REPORTS
        .iter()
        .map(|part| u64::try_from(count(part)).unwrap())
        .sum();
    println!(
        "Starts with no line (ended by the kill, the order or a close, or a check of Codex): {}.",
        play.starts().saturating_sub(reported)
    );
    show_totals(play, texts, &models);
    let result = play.stage.view(&["result", id]);
    println!("{}", hide(result.lines().next().unwrap_or_default(), id));
    check(play, &all, &result)
}

/// The tokens and the price of each model.
type Models = BTreeMap<String, (u64, Option<f64>)>;

/// Print the lines about seats of each runner, and add up its numbers.
fn show_events(texts: &[String], id: &str) -> Models {
    let mut models = Models::new();
    for (i, text) in texts.iter().enumerate() {
        println!("Runner {}:", i + 1);
        for line in text.lines().filter(|line| is_event(line)) {
            println!("  {}", hide(public(line), id));
        }
        // A killed runner prints no totals. Then only its saved answers have numbers.
        let is_total = |line: &&str| line.starts_with("claude ") || line.starts_with("codex ");
        let totals: Vec<_> = text.lines().filter(is_total).collect();
        let saved = text.lines().filter(|line| line.contains(": Saved as e"));
        let lines: Vec<_> = if totals.is_empty() {
            saved.collect()
        } else {
            totals
        };
        for line in lines {
            let model = line.split(':').next().unwrap_or_default();
            let model = model.split_once(' ').map_or(model, |(seat, rest)| {
                if seat.starts_with('s') { rest } else { model }
            });
            let sum = models.entry(model.to_owned()).or_default();
            let (tokens, price) = usage(line);
            sum.0 += tokens.unwrap_or(0);
            if let Some(price) = price {
                *sum.1.get_or_insert(0.0) += price;
            }
        }
    }
    let waits = texts.last().map_or(0, |text| {
        text.lines().filter(|line| line.contains(WAITS)).count()
    });
    println!("Lines about an agent of the earlier runner: {waits}.");
    models
}

/// Print the numbers of each model, and the number of starts.
fn show_totals(play: &Rehearsal<'_>, texts: &[String], models: &Models) {
    for (model, (tokens, price)) in models {
        let price = price.map_or("no cost reported".into(), |price| {
            format!("${price:.4} as reported")
        });
        println!("{model}: {tokens} tokens, {price}.");
    }
    let counted = texts.iter().map(|text| counted(text)).sum();
    println!(
        "Starts not in these totals: {}. They gave no number of tokens, or the killed runner did not show it.",
        play.starts().saturating_sub(counted)
    );
    println!(
        "Starts over all runners: {} of {}.",
        play.starts(),
        play.permit.cap
    );
}

/// Fail if the output of a runner or a view has a text that it must not have.
fn check(play: &Rehearsal<'_>, all: &str, result: &str) -> Run<()> {
    let id = &play.talk.id;
    let log = Log::read(&play.stage.keep_log(play.permit, "log"), id);
    println!("Saved kinds: {:?}.", log.kinds());
    if log.shown_in(all, result).is_some() || all.contains(&format!("{id}-")) {
        return Err("Safety: the output of a runner has a word or a text of the talk.".into());
    }
    if log.shows_ballot(&play.course.views) {
        return Err("Safety: a view showed a ballot in the sealed vote.".into());
    }
    if play.starts() > play.permit.cap {
        return Err("Safety: the runner went above the cap of starts.".into());
    }
    Ok(())
}

/// A line about a seat, such as `s1 claude opus: ...`.
fn is_event(line: &str) -> bool {
    let is_seat = line.strip_prefix('s').is_some_and(|rest| {
        rest.split_once(' ')
            .is_some_and(|(number, _)| number.parse::<u16>().is_ok())
    });
    is_seat || line.contains(WAITS) || line.contains(" is new to the hall.")
}

/// The error text of a program can hold a part of an answer. It stays in the raw output.
fn public(line: &str) -> &str {
    ["It reported: ", "Its last error line: ", "Codex reported: "]
        .iter()
        .filter_map(|mark| line.find(mark).map(|at| at + mark.len() - 1))
        .min()
        .map_or(line, |end| &line[..end])
}

/// The number of starts whose tokens the sums have. The saved number of starts in the totals of a
/// runner is for all runners, and the line after them says how many it did not add.
fn counted(text: &str) -> u64 {
    let number = |start: &str| -> Option<u64> {
        text.lines()
            .find_map(|line| line.strip_prefix(start)?.split(' ').next()?.parse().ok())
    };
    match number("Starts: ") {
        Some(starts) => starts.saturating_sub(number("Not in these totals: ").unwrap_or(0)),
        // A killed runner.
        None => text
            .lines()
            .filter(|line| line.contains(": Saved as e") && usage(line).0.is_some())
            .map(|_| 1)
            .sum(),
    }
}

/// The tokens and the price of a line such as `14 s, 120 tokens, $0.2500.`
fn usage(line: &str) -> (Option<u64>, Option<f64>) {
    let words: Vec<_> = line.split(' ').collect();
    let tokens = words
        .windows(2)
        .find(|pair| pair[1].starts_with("tokens"))
        .and_then(|pair| pair[0].parse().ok());
    let price = words
        .iter()
        .find_map(|word| word.strip_prefix('$')?.trim_end_matches('.').parse().ok());
    (tokens, price)
}

#[test]
fn the_summary_reads_the_lines_of_the_runner() {
    let saved = "s1 claude opus: Saved as e12. 14 s, 120 tokens, $0.2500.";
    assert!(is_event(saved) && !is_event("s1: claude opus") && !is_event("sealed"));
    assert_eq!(usage(saved), (Some(120), Some(0.25)));
    assert_eq!(usage("codex default: 1050 tokens."), (Some(1050), None));
    let failed = "s2 codex default: Try 1 of 3 failed. It gave no answer. It reported: A secret.";
    assert_eq!(
        public(failed),
        "s2 codex default: Try 1 of 3 failed. It gave no answer. It reported:"
    );
    assert_eq!(public(saved), saved);

    let plan = "Starts: at most 48, 9 used.\n";
    let silent = "s2 codex default: Saved as e13. 9 s, no tokens reported.";
    let killed = format!("{plan}{saved}\n{silent}\n{failed}\n");
    assert_eq!(counted(&killed), 1);
    let ended = format!("{killed}Starts: 12 of 48.\nclaude opus: 240 tokens, $0.5000.\n");
    assert_eq!(counted(&ended), 12);
    let missing = "Not in these totals: 10 starts. Another runner made them, \
                   their agents gave no token count, or a crash left them counted without agents.\n";
    assert_eq!(counted(&(ended + missing)), 2);
}
