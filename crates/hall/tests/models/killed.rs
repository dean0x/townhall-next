//! A runner dies while its Codex agent works, and a second runner takes the same seat. A launcher
//! records each agent and measures its memory, so no step here lists the programs of the system.

use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::symlink;

use super::*;
use crate::stage::find;

/// The check of a new Codex, one agent of each runner, and one more try.
pub const CAP: u64 = 4;
/// With fewer starts the second runner can not work after the check of a new Codex.
pub const LEAST: u64 = 3;
const MEASURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/measure.sh");
/// The folder of the launcher, in the output folder.
const FOLDER: &str = "agents";
/// The runners carry only s1. The first step then waits for the other seats and starts nobody else.
const ONE_SEAT: [&str; 4] = ["--codex", "default=1", "--width", "1"];
const TALK_SEATS: usize = 3;
/// A runner ends each agent after 5 minutes, and the test ends the first one 6 minutes after the kill.
const TEST_TIME: Duration = Duration::from_secs(30 * 60);
/// The agent has its lock for this time before the kill. It then has its card too.
const WORK: Duration = Duration::from_secs(1);
const SAVED: &str = ": Saved as e";
/// With one of these lines a seat gets no more start in its step.
const SEAT_ENDS: [&str; 3] = [
    SAVED,
    "This seat gives no answer in this step.",
    "This seat has no try left in this step.",
];

/// Put the launcher in the place of codex in this folder. It records each start in `dir`.
pub(super) fn put_launcher(folder: &Path, dir: &Path, real: &Path) {
    make_dir(dir, 0o700);
    let real = [real.as_os_str().as_bytes(), b"\n"].concat();
    fs::write(dir.join("real"), real).unwrap();
    symlink(MEASURE, folder.join("codex")).unwrap();
    symlink(dir, folder.join("codex.d")).unwrap();
}

/// The largest memory of one start in bytes. Nothing if the start did not end by itself.
pub(super) fn memory(dir: &Path, start: usize) -> Option<u64> {
    let text = fs::read_to_string(dir.join(format!("{start}.memory"))).ok()?;
    let mut lines = text.lines();
    let line = lines.find(|line| line.ends_with("maximum resident set size"))?;
    line.split_whitespace().next()?.parse().ok()
}

fn has_ended_seat(out: &Path) -> bool {
    let text = fs::read_to_string(out).unwrap();
    SEAT_ENDS.iter().any(|line| text.contains(line))
}

/// Kill the runner alone, but only while its agent holds the lock of a seat.
fn first_part(play: &Rehearsal<'_>, runner: &mut Runner) -> Run<Orphans> {
    let mut since: Option<Instant> = None;
    while !runner.has_ended() && !has_ended_seat(&runner.out) {
        play.round(LOOK)?;
        if locks(&play.talk, &runner.children()).is_empty() {
            since = None;
            continue;
        }
        if since.get_or_insert_with(Instant::now).elapsed() < WORK {
            continue;
        }
        if let Some(orphans) = Orphans::of(runner, &play.talk, true) {
            return Ok(orphans);
        }
    }
    Err("NOT DONE: the first agent ended before the test could kill its runner.".into())
}

/// Follow the second runner until its seat ended and no first agent lives.
fn second_part(play: &Rehearsal<'_>, runner: &mut Runner, orphans: &mut Orphans) -> Run<()> {
    let mut is_done = false;
    while !is_done || !orphans.living().is_empty() {
        play.round(LOOK)?;
        is_done = runner.has_ended() || has_ended_seat(&runner.out);
        // The launcher records the agents of both runners.
        let old = orphans.all.iter().map(|orphan| orphan.pid).collect();
        orphans.watch(&play.talk, &(&runner.children() - &old))?;
    }
    if !fs::read_to_string(&runner.out).unwrap().contains(SAVED) {
        return Err("NOT DONE: the second runner saved no answer.".into());
    }
    Ok(())
}

pub fn run(permit: &mut Permit) -> Run<()> {
    tool("lsof", &["-v"]).map_err(|_| "Nothing started. The test needs lsof.")?;
    // The program counts its own starts up to this cap, over both runners.
    permit.take(permit.cap)?;
    make_dir(&permit.out.join(REFUSED), 0o700);
    let dir = permit.out.join(FOLDER);
    let stage = Stage::new();
    put_launcher(stage.first_folder(), &dir, &find("codex")?);
    let talk = stage.open(QUESTION, OPTIONS, TALK_SEATS, false);
    let play = Rehearsal {
        permit,
        stage,
        talk,
        end: Instant::now() + TEST_TIME,
        course: Course::default(),
    };
    let start = |play: &Rehearsal<'_>, name: &str| {
        let (stage, talk) = (&play.stage, &play.talk);
        Runner::start(permit, stage, talk, name, &ONE_SEAT, Some(&dir))
    };
    let mut first = start(&play, "runner-1.txt")?;
    let mut outputs = vec![first.out.clone()];
    let mut killed = HashSet::new();
    let result = first_part(&play, &mut first).and_then(|mut orphans| {
        println!("The test killed the first runner while its agent had the lock of a seat.");
        killed.extend(orphans.all.iter().map(|orphan| orphan.pid));
        let result = start(&play, "runner-2.txt").and_then(|mut second| {
            outputs.push(second.out.clone());
            second_part(&play, &mut second, &mut orphans)
        });
        orphans.show();
        result
    });
    // The end of a runner is the end of its agents, and it then prints its numbers.
    drop(first);
    let texts: Vec<_> = outputs
        .iter()
        .map(|path| fs::read_to_string(path).unwrap())
        .collect();
    let models = show_events(&texts, &play.talk.id);
    show_totals(&play, &texts, &models);
    show_memory(&dir, &killed);
    // Only one seat works, so neither runner can reach a result.
    result.and(check(&play, &texts.concat(), ""))
}

fn show_memory(dir: &Path, killed: &HashSet<Pid>) {
    println!("Largest memory of one program of each agent:");
    for n in 1..=LAUNCHES {
        let Ok(text) = fs::read_to_string(dir.join(format!("{n}.pid"))) else {
            break;
        };
        let of = if pid(&text).is_some_and(|pid| killed.contains(&pid)) {
            ", of the killed runner"
        } else {
            ""
        };
        match memory(dir, n) {
            Some(bytes) => println!("  Start {n}{of}: {} MB.", bytes / 1_000_000),
            None => println!("  Start {n}{of}: not known, because the agent was ended."),
        }
    }
}
