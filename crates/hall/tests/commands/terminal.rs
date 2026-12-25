use std::fs;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Output};

use rustix::process::{Pid, Signal, getsid, kill_process};

use crate::{Home, open, output, text};

const PID_FILE: &str = "HALL_TEST_TERMINAL_PID";
const TALK: &str = "HALL_TEST_TERMINAL_TALK";
const MATRIX: &str = "HALL_TEST_TERMINAL_MATRIX";

#[test]
fn a_real_terminal_allows_control_only_without_an_agent_mark() {
    let home = Home::new();
    let mut server = home.serve();
    let opened = open(&home);
    let talk = opened["talk"].as_str().unwrap();

    let ordered = terminal(&home, Some(talk), false);
    assert_eq!(ordered.status.code(), Some(0), "{ordered:?}");
    assert!(text(&ordered.stdout).contains("person, terminal"));

    let refused = terminal(&home, Some(talk), true);
    assert_eq!(refused.status.code(), Some(0), "{refused:?}");
    assert!(text(&refused.stdout).contains("Checked 132 marked commands."));

    let stopped = terminal(&home, None, false);
    assert_eq!(stopped.status.code(), Some(0), "{stopped:?}");
    assert!(server.wait().success());
    assert!(home.greeting().is_none());
}

fn terminal(home: &Home, talk: Option<&str>, marked: bool) -> Output {
    const SCRIPT: &str = "/usr/bin/script";
    const ARGS: [&str; 4] = [
        "--ignored",
        "--exact",
        "terminal::terminal_child",
        "--nocapture",
    ];
    assert!(
        fs::metadata(SCRIPT).is_ok(),
        "The terminal test needs /usr/bin/script."
    );
    let runner = std::env::current_exe().unwrap_or_else(|error| panic!("{error}"));
    let mut script = Command::new(SCRIPT);
    if cfg!(target_os = "macos") {
        script.args(["-q", "/dev/null"]).arg(runner).args(ARGS);
    } else {
        let path = runner
            .to_str()
            .unwrap_or_else(|| panic!("The test path is not UTF-8."));
        let path = path.replace('\'', "'\\''");
        script.args([
            "-qec",
            &format!("exec '{path}' {}", ARGS.join(" ")),
            "/dev/null",
        ]);
    }
    let dir = home
        .path
        .parent()
        .unwrap_or_else(|| panic!("The home has no parent."));
    let mut child = TerminalChild(Some(
        tempfile::NamedTempFile::new_in(dir).unwrap_or_else(|error| panic!("{error}")),
    ));
    let pid_file = child
        .0
        .as_ref()
        .unwrap_or_else(|| panic!("The pid file is missing."));
    // An empty environment clears every agent mark, including marks added later.
    script
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir)
        .env("HALL_HOME", &home.path)
        .env(PID_FILE, pid_file.path());
    if let Some(talk) = talk {
        script.env(TALK, talk);
    }
    if marked {
        script.env(MATRIX, "1");
    }
    let out = output(&mut script);
    drop(child.0.take());
    out
}

struct TerminalChild(Option<tempfile::NamedTempFile>);

impl Drop for TerminalChild {
    fn drop(&mut self) {
        let Some(file) = &self.0 else { return };
        // Remove the path first so a late launcher cannot start hall.
        drop(fs::remove_file(file.path()));
        let mut value = String::new();
        if file.as_file().take(32).read_to_string(&mut value).is_ok()
            && let Some(line) = value.strip_suffix('\n')
            && let Ok(raw) = line.parse()
            && let Some(pid) = Pid::from_raw(raw)
            && getsid(Some(pid)).ok() == Some(pid)
        {
            let _ = kill_process(pid, Signal::KILL);
        }
    }
}

#[test]
#[ignore = "entry point for the terminal test"]
fn terminal_child() {
    let path = std::env::var_os(PID_FILE).unwrap();
    let mut marker = fs::File::options().write(true).open(&path).unwrap();
    writeln!(marker, "{}", std::process::id()).unwrap();
    assert!(
        fs::metadata(path).is_ok(),
        "The terminal test stopped before launch."
    );
    if std::env::var_os(MATRIX).is_some() {
        let talk = std::env::var(TALK).unwrap_or_else(|error| panic!("{error}"));
        marked_commands(&talk);
        return;
    }
    let mut hall = Command::new(env!("CARGO_BIN_EXE_hall"));
    if let Some(talk) = std::env::var_os(TALK) {
        hall.args(["order", "Check the meter.", "--talk"]).arg(talk);
    } else {
        hall.args(["serve", "--stop"]);
    }
    panic!("Could not run hall: {}", hall.exec());
}

fn marked_commands(talk: &str) {
    use crate::doors::{MARKS, controls};
    let ruling = format!("{talk}-o0");
    let controls = controls(talk, &ruling);
    let stop = ["serve", "--stop"];
    let mut count = 0;
    for mark in MARKS {
        for value in ["", "1"] {
            for args in controls.iter().map(Vec::as_slice).chain([stop.as_slice()]) {
                let result = output(
                    Command::new(env!("CARGO_BIN_EXE_hall"))
                        .args(args)
                        .env(mark, value),
                );
                assert_eq!(
                    result.status.code(),
                    Some(5),
                    "{}: {mark}={value:?}: {result:?}",
                    args[0]
                );
                count += 1;
            }
        }
    }
    let words = output(Command::new(env!("CARGO_BIN_EXE_hall")).args(["due", talk, "--words"]));
    assert_eq!(words.status.code(), Some(5), "{words:?}");
    println!("Checked {count} marked commands.");
}
