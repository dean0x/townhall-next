//! The check for a second agent of one seat, and the launcher that measures an agent, with a
//! stand-in for Codex.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use super::killed::{memory, put_launcher};
use super::*;
use crate::Place;
use crate::support::wait_until;

const LAUNCHER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/launcher.sh");

struct Scene {
    place: Place,
    stage: Stage,
    talk: Talk,
    /// The folder of the launcher that measures an agent.
    launches: Option<PathBuf>,
}

impl Scene {
    /// `mode` says how each agent of the talk works.
    fn new(mode: &str) -> Self {
        let place = Place::new();
        let stage = Stage::new();
        let talk = stage.open(QUESTION, OPTIONS, 3, false);
        let scene = Self {
            place,
            stage,
            talk,
            launches: None,
        };
        scene.write("all", mode);
        scene
    }

    /// Put a launcher before the stand-in, as the real package of Codex does.
    fn launcher(&self, as_child: bool) {
        let real = self.move_codex();
        symlink(LAUNCHER, self.place.path("bin/codex")).unwrap();
        if as_child {
            fs::write(real.with_file_name("as-child"), "").unwrap();
        }
    }

    /// Put the launcher that measures an agent before the stand-in.
    fn measure(&mut self) {
        let dir = self.place.path("agents");
        put_launcher(&self.place.path("bin"), &dir, &self.move_codex());
        self.launches = Some(dir);
    }

    fn move_codex(&self) -> PathBuf {
        let real = self.place.path("real");
        make_dir(&real, 0o700);
        let real = real.join("codex");
        fs::rename(self.place.path("bin/codex"), &real).unwrap();
        real
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.place.path("stub").join(name), format!("{text}\n")).unwrap();
    }

    fn wait(&self, name: &str) {
        let file = self.place.path("stub").join(name);
        assert!(wait_until(|| file.exists()), "{name}");
    }

    /// Start a runner for s1 that finds only the stand-in.
    fn runner(&self, name: &str) -> Runner {
        let out = self.place.path("out").join(name);
        let file = private(&out).unwrap();
        let args = ["run", &self.talk.id, "--lead", &self.talk.lead];
        let child = self
            .stage
            .home
            .command(&args)
            .args(["--codex", "default=1", "--details"])
            .env("HOME", self.place.path(""))
            .env("TMPDIR", self.place.path(""))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.place.path("bin").display()),
            )
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(file.try_clone().unwrap())
            .stderr(file)
            .spawn()
            .unwrap();
        Runner {
            process: Process(child),
            out,
            launches: self.launches.clone(),
        }
    }
}

/// Look until `done`, but not longer than 5 s.
fn look(
    orphans: &mut Orphans,
    talk: &Talk,
    runner: Option<&Runner>,
    mut done: impl FnMut(&Orphans) -> bool,
) -> Run<()> {
    let end = Instant::now() + Duration::from_secs(5);
    while !done(orphans) {
        assert!(Instant::now() < end, "The check saw no end.");
        sleep(LOOK);
        let old: HashSet<_> = orphans.all.iter().map(|orphan| orphan.pid).collect();
        let children = runner.map(Runner::children).unwrap_or_default();
        orphans.watch(talk, &(&children - &old))?;
    }
    Ok(())
}

#[test]
fn a_launcher_keeps_the_lock_and_passes() {
    for launcher in ["becomes codex", "starts codex", "measures codex"] {
        let mut scene = Scene::new("hold");
        match launcher {
            "measures codex" => scene.measure(),
            _ => scene.launcher(launcher == "starts codex"),
        }
        let mut first = scene.runner("1");
        scene.wait("start-1/ready");
        let mut orphans = Orphans::of(&mut first, &scene.talk, false).unwrap();
        let second = scene.runner("2");
        let waits = |orphans: &Orphans| {
            orphans.since.elapsed() > HELPER + 3 * LOOK
                && fs::read_to_string(&second.out).unwrap().contains(WAITS)
        };
        look(&mut orphans, &scene.talk, Some(&second), waits).unwrap();
        let [agent] = &orphans.all[..] else {
            panic!("{} children", orphans.all.len());
        };
        assert_eq!(agent.seat.as_deref(), Some("s1"));
        assert!(agent.looks >= 2 && agent.locked == agent.looks);
        assert_eq!(scene.place.starts(), 1);
        scene.write("go", "");
        let is_gone = |orphans: &Orphans| orphans.living().is_empty();
        look(&mut orphans, &scene.talk, Some(&second), is_gone).unwrap();
        let line = orphans.all[0].line();
        assert!(line.contains(" of the killed runner, s1: it was gone "));
        assert!(!line.contains("at the first look"), "{line}");
    }
}

#[test]
fn a_second_agent_of_a_seat_is_found() {
    let scene = Scene::new("bare");
    scene.write("s1.2", "hold");
    let mut first = scene.runner("1");
    scene.wait("start-1/ready");
    let mut orphans = Orphans::of(&mut first, &scene.talk, false).unwrap();
    scene.write("bare", "");
    scene.wait("start-1/bare");
    let second = scene.runner("2");
    scene.wait("start-2/ready");
    let found = look(&mut orphans, &scene.talk, Some(&second), |_| false);
    assert_eq!(
        found.unwrap_err(),
        "Safety: s1 got a second agent, and its first one still lives."
    );
}

#[test]
fn an_agent_that_lives_on_with_no_lock_is_found() {
    let scene = Scene::new("bare");
    scene.write("bare", "");
    let mut first = scene.runner("1");
    scene.wait("start-1/bare");
    let mut orphans = Orphans::of(&mut first, &scene.talk, false).unwrap();
    let found = look(&mut orphans, &scene.talk, None, |_| false).unwrap_err();
    let age = orphans.since.elapsed();
    assert!(age >= HELPER && age < 2 * HELPER, "{age:?}");
    assert!(
        found.starts_with(
            "Safety: the program bash of the killed runner, no known seat, still lives 1."
        ),
        "{found}"
    );
    assert!(
        found.ends_with(" s after the kill and has no lock."),
        "{found}"
    );
}

#[test]
fn a_short_helper_passes_and_each_line_says_what_the_test_saw() {
    let talk = Talk {
        id: "T1".into(),
        lead: String::new(),
        words: Vec::new(),
    };
    for (time, end) in [
        ("0", "it was gone at the first look."),
        ("0.6", " s after the kill. It had a lock at 0 of "),
    ] {
        let mut helper = Process(Command::new("/bin/sleep").arg(time).spawn().unwrap());
        if time == "0" {
            helper.wait();
        }
        let mut orphans = Orphans {
            all: vec![Orphan::new(
                Pid::from_child(&helper.0),
                "sleep".into(),
                None,
            )],
            since: Instant::now(),
        };
        // The test must reap its own child. Nobody else does it.
        look(&mut orphans, &talk, None, |orphans| {
            helper.0.try_wait().unwrap();
            orphans.living().is_empty()
        })
        .unwrap();
        let line = orphans.all[0].line();
        assert!(
            line.starts_with("Program sleep of the killed runner, no known seat: it was gone ")
        );
        assert!(line.contains(end), "{line}");
    }
}

/// A program for the launcher, its exit and its output, with and without the launcher.
#[test]
fn the_launcher_changes_no_output_and_no_end_of_a_program() {
    let place = tempfile::tempdir().unwrap();
    let real = place.path().join("real");
    let dir = place.path().join("agents");
    put_launcher(place.path(), &dir, &real);
    // The hall ends the whole group of an agent with KILL, so the launcher ends in the same way.
    let ends = ["exit 0", "exit 7", "kill -TERM $$", "kill -KILL 0"];
    for (n, end) in ends.into_iter().enumerate() {
        let script = format!("#!/bin/sh\ncat\necho \"$@\"\necho lock >&2\n{end}\n");
        fs::write(&real, script).unwrap();
        fs::set_permissions(&real, PermissionsExt::from_mode(0o700)).unwrap();
        let run = |program: &Path| {
            let mut input = tempfile::tempfile().unwrap();
            std::io::Write::write_all(&mut input, b"card\n").unwrap();
            std::io::Seek::rewind(&mut input).unwrap();
            let mut command = Command::new(program);
            command.args(["exec", "a b", ""]).process_group(0);
            crate::support::output_with_input(&mut command, input.into())
        };
        let (alone, measured) = (run(&real), run(&place.path().join("codex")));
        assert_eq!(measured.status, alone.status, "{end}");
        assert_eq!(measured.stdout, alone.stdout, "{end}");
        assert!(measured.stderr.starts_with(b"lock\n"), "{end}");
        let bytes = memory(&dir, n + 1);
        assert_eq!(bytes.is_some(), n < 3, "{end}");
        assert!(bytes.is_none_or(|bytes| bytes > 100_000), "{end}");
    }
}

#[test]
fn a_stop_ends_a_measured_agent_and_it_has_no_number() {
    let mut scene = Scene::new("hold");
    scene.measure();
    let mut runner = scene.runner("1");
    scene.wait("start-1/ready");
    let text = fs::read_to_string(scene.place.path("stub/start-1/pid")).unwrap();
    let agent = pid(&text).unwrap();
    let launched = runner.children();
    assert!(launched.len() == 1 && !launched.contains(&agent));
    kill_process(runner.pid(), Signal::TERM).unwrap();
    assert!(wait_until(|| runner.has_ended()));
    assert!(wait_until(|| !is_alive(agent)));
    assert_eq!(runner.children(), HashSet::new());
    assert_eq!(memory(runner.launches.as_ref().unwrap(), 1), None);
}

#[test]
fn a_runner_whose_agent_has_no_seat_is_not_killed() {
    let mut scene = Scene::new("auto");
    scene.write("version", "codex-cli 9.9.9");
    scene.write("check", "hold");
    scene.measure();
    let mut runner = scene.runner("1");
    scene.wait("start-1/ready");
    assert_eq!(runner.children().len(), 1);
    assert!(Orphans::of(&mut runner, &scene.talk, true).is_none());
    assert!(!runner.has_ended());
    scene.write("go", "");
    assert!(wait_until(|| {
        fs::read_to_string(&runner.out)
            .unwrap()
            .contains(": Saved as e")
    }));
}

/// A new Codex, so that its check is one more start. The first agent of s1 holds.
fn codex_run(modes: &[(&str, &str)]) -> Place {
    let place = Place::new();
    for (name, text) in [("version", "codex-cli 9.9.9")].iter().chain(modes) {
        fs::write(place.path("stub").join(name), format!("{text}\n")).unwrap();
    }
    place
}

/// Run the test, and let the first agent go on when the second runner waits for it.
fn run_killed(place: &Place, starts: &str) -> (bool, String) {
    let out = place.path("out");
    let second = out.join("runner-2.txt");
    let has_ended = AtomicBool::new(false);
    let shown = std::thread::scope(|scope| {
        scope.spawn(|| {
            let waits = || fs::read_to_string(&second).is_ok_and(|text| text.contains(WAITS));
            wait_until(|| waits() || has_ended.load(Ordering::Relaxed));
            if waits() {
                // The second runner asks for the lock again after one second.
                sleep(Duration::from_millis(1500));
                assert_eq!(place.starts(), 2);
                fs::write(place.path("stub/go"), "").unwrap();
            }
        });
        let shown = place.run("killed_codex", Some(starts), Some(&out));
        has_ended.store(true, Ordering::Relaxed);
        shown
    });
    let all = format!("{}{}", text(&shown.stdout), text(&shown.stderr));
    (shown.status.success(), all)
}

#[test]
fn the_second_runner_waits_and_each_agent_has_a_number() {
    let place = codex_run(&[("s1.1", "hold")]);
    let (is_good, all) = run_killed(&place, "99");
    assert!(is_good, "{all}");
    assert_eq!(place.starts(), 3, "{all}");
    for line in [
        "killed_codex: cap of starts 4.\n",
        "The test killed the first runner while its agent had the lock of a seat.\n",
        "Lines about an agent of the earlier runner: 1.\n",
        "Program codex of the killed runner, s1: it was gone ",
        "Starts over all runners: 3 of 4.\n",
        "Saved kinds: {\"fact\": 1}.\n",
    ] {
        assert!(all.contains(line), "No line: {line}\n{all}");
    }
    let (_, memory) = all.split_once("one program of each agent:\n").unwrap();
    for start in [
        "  Start 1: ",
        "  Start 2, of the killed runner: ",
        "  Start 3: ",
    ] {
        let line = memory.lines().find(|line| line.starts_with(start));
        assert!(line.is_some_and(|line| line.ends_with(" MB.")), "{all}");
    }
}

#[test]
fn killed_codex_never_goes_above_its_cap() {
    // The check, the killed agent, and two of the three tries of the second runner.
    let wrong = ("s1", "text\nA wrong form.");
    let place = codex_run(&[("s1.1", "hold"), wrong]);
    let (is_good, all) = run_killed(&place, "99");
    assert_eq!(place.starts(), 4, "{all}");
    assert!(
        !is_good && all.contains("Starts over all runners: 4 of 4.\n"),
        "{all}"
    );
    assert!(
        all.contains("NOT DONE: the second runner saved no answer."),
        "{all}"
    );

    // The check, and two of the three tries of an agent that fails.
    let place = codex_run(&[("s1", "fail\nNo login.")]);
    let (is_good, all) = run_killed(&place, "3");
    assert_eq!(place.starts(), 3, "{all}");
    assert!(
        !is_good && all.contains("NOT DONE: the first agent ended"),
        "{all}"
    );
}
