//! The check for a second agent of one seat, with a stand-in for Codex.

use std::fs;
use std::os::unix::fs::symlink;

use super::*;
use crate::Place;
use crate::support::wait_until;

const LAUNCHER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/launcher.sh");

struct Scene {
    place: Place,
    stage: Stage,
    talk: Talk,
}

impl Scene {
    /// `mode` says how each agent of the talk works.
    fn new(mode: &str) -> Self {
        let place = Place::new();
        let stage = Stage::new();
        let talk = stage.open(QUESTION, OPTIONS, 3, false);
        let scene = Self { place, stage, talk };
        scene.write("all", mode);
        scene
    }

    /// Put a launcher before the stand-in, as the real package of Codex does.
    fn launcher(&self, as_child: bool) {
        let (real, codex) = (self.place.path("real"), self.place.path("bin/codex"));
        make_dir(&real, 0o700);
        fs::rename(&codex, real.join("codex")).unwrap();
        symlink(LAUNCHER, codex).unwrap();
        if as_child {
            fs::write(real.join("as-child"), "").unwrap();
        }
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
            .args(["--codex", "default=1"])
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
        orphans.watch(talk, &runner.map(Runner::children).unwrap_or_default())?;
    }
    Ok(())
}

#[test]
fn a_launcher_keeps_the_lock_and_passes() {
    for as_child in [false, true] {
        let scene = Scene::new("hold");
        scene.launcher(as_child);
        let mut first = scene.runner("1");
        scene.wait("start-1/ready");
        let mut orphans = Orphans::of(&mut first, &scene.talk).unwrap();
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
    let mut orphans = Orphans::of(&mut first, &scene.talk).unwrap();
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
    let mut orphans = Orphans::of(&mut first, &scene.talk).unwrap();
    let found = look(&mut orphans, &scene.talk, None, |_| false).unwrap_err();
    let age = orphans.since.elapsed();
    assert!(age >= HELPER && age < 2 * HELPER, "{age:?}");
    // The system chooses the program behind /bin/sh.
    let is_right = ["sh", "bash"].iter().any(|name| {
        found.starts_with(&format!(
            "Safety: the program {name} of the killed runner, no known seat, still lives 1."
        ))
    });
    assert!(is_right, "{found}");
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
