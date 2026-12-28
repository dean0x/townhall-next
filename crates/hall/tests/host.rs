//! The home, the lock, the socket and the start of the process.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::Path;
use std::process::Stdio;

use rustix::process::Pid;
use support::{Home, Process, make_dir, output, text};

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

fn refused(home: &Home, words: &str) {
    let result = home.run(&["serve"]);
    let error = text(&result.stderr);
    assert_eq!(result.status.code(), Some(5), "{error}");
    assert!(error.contains(words), "{error}");
    assert!(home.greeting().is_none());
}

#[test]
fn serve_opens_a_private_home_and_answers_again() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let wanted = format!("The hall is open: hall {}\n", env!("CARGO_PKG_VERSION"));
    let first = home.run(&["serve"]);
    assert_eq!(text(&first.stdout), wanted, "{}", text(&first.stderr));
    let pid = home.server_pid().unwrap();
    assert_eq!(text(&home.run(&["serve"]).stdout), wanted);
    assert_eq!(home.server_pid(), Some(pid));

    assert_eq!(mode(&home.path), 0o700);
    for entry in fs::read_dir(&home.path).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(mode(&path), 0o600, "{}", path.display());
    }
}

#[test]
fn serve_uses_the_default_home_and_its_own_runtime() {
    let mut home = Home::new();
    home.path.set_file_name(".hall");
    let _stop = home.stop_on_drop();
    let result = output(
        home.command(&["serve"])
            .env_remove("HALL_HOME")
            .env("TOKIO_WORKER_THREADS", "0"),
    );
    assert!(result.status.success(), "{}", text(&result.stderr));
    assert!(home.greeting().is_some());
}

#[test]
fn the_process_gets_parent_process_1_and_its_own_session() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    assert!(home.run(&["serve"]).status.success());
    let pid = home.server_pid().unwrap();
    assert_eq!(rustix::process::getsid(Some(pid)).unwrap(), pid);
    assert!(home.is_orphan(rustix::process::getpid()));
}

#[test]
fn a_command_that_goes_on_is_not_the_parent_of_the_process() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let mut first = home.serve();
    let open = "open decision Where? --seats 3 --option Here. --option There. --json";
    let open: Vec<_> = open.split(' ').collect();
    let opened = home.run(&open);
    let opened: serde_json::Value = serde_json::from_slice(&opened.stdout).unwrap();
    first.kill();
    let mut watch = Process(
        home.command(&[
            "watch",
            "--follow",
            opened["data"]["talk"].as_str().unwrap(),
        ])
        .stdout(Stdio::null())
        .spawn()
        .unwrap(),
    );
    assert!(home.wait_for_answer());
    assert!(home.is_orphan(Pid::from_child(&watch.0)));
    assert!(watch.0.try_wait().unwrap().is_none());
}

#[test]
fn a_failed_start_gives_each_command_the_same_reason() {
    let home = Home::new();
    make_dir(&home.path, 0o700);
    let path = home.path.join("serve.log");
    fs::write(&path, "").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let start = format!(
        "The hall did not start: Not safe: {} must be a file ",
        path.display()
    );
    let serve = home.run(&["serve"]);
    assert!(text(&serve.stderr).starts_with(&start), "{serve:?}");
    for args in [
        &["run", "t4kc", "--claude", "opus=1"][..],
        &["watch", "--follow"],
        &["watch"],
    ] {
        let out = home.run(args);
        assert_eq!(out.status.code(), Some(5), "{out:?}");
        assert_eq!(text(&out.stderr), text(&serve.stderr));
    }
}

#[test]
fn many_starts_at_the_same_time_give_one_process() {
    let home = Home::new();
    concurrent_starts(&home);
}

fn concurrent_starts(home: &Home) {
    let _stop = home.stop_on_drop();
    let mut starts: Vec<_> = (0..8)
        .map(|_| {
            Process(
                home.command(&["serve"])
                    .stdout(Stdio::null())
                    .spawn()
                    .unwrap(),
            )
        })
        .collect();
    for start in &mut starts {
        assert!(start.wait().success());
    }
    let pid = home.server_pid().unwrap();
    // A later process sees the lock and ends without a touch of the socket.
    assert!(home.run(&["serve", "--detached"]).status.success());
    assert_eq!(home.server_pid(), Some(pid));
}

#[cfg(debug_assertions)]
#[test]
fn a_start_retries_after_an_older_process_ends_its_drain() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixDatagram, UnixStream};
    use std::time::Duration;

    let home = Home::new();
    let _stop = home.stop_on_drop();
    let mut old = home.serve();
    let peer = || {
        let peer = UnixStream::connect(home.path.join("hall.sock"))
            .unwrap_or_else(|error| panic!("{error}"));
        peer.set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap_or_else(|error| panic!("{error}"));
        peer.set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap_or_else(|error| panic!("{error}"));
        let mut peer = BufReader::new(peer);
        let mut greeting = String::new();
        assert!(
            peer.read_line(&mut greeting)
                .unwrap_or_else(|error| panic!("{error}"))
                > 0
        );
        peer
    };
    let held = peer();
    let mut stop = peer();
    writeln!(
        stop.get_mut(),
        r#"{{"protocol":3,"stop":{{"door":"terminal"}}}}"#
    )
    .unwrap_or_else(|error| panic!("{error}"));
    let mut reply = String::new();
    stop.read_line(&mut reply)
        .unwrap_or_else(|error| panic!("{error}"));
    let reply: serde_json::Value =
        serde_json::from_str(&reply).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(reply["exit"], 0);

    let event_path = home.path.with_file_name("starts.sock");
    let events = UnixDatagram::bind(&event_path).unwrap_or_else(|error| panic!("{error}"));
    events
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap_or_else(|error| panic!("{error}"));
    let mut start = Process(
        home.command(&["serve"])
            .env("HALL_TEST_START_EVENTS", &event_path)
            .stdout(Stdio::null())
            .spawn()
            .unwrap_or_else(|error| panic!("{error}")),
    );
    let mut event = [0; 16];
    let len = events
        .recv(&mut event)
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(&event[..len], b"start deferred");
    assert!(
        old.0
            .try_wait()
            .unwrap_or_else(|error| panic!("{error}"))
            .is_none()
    );
    drop(held);
    assert!(old.wait().success());
    assert!(start.wait().success());
    assert!(home.greeting().is_some());
}

#[test]
fn a_new_process_replaces_the_socket_of_a_dead_one() {
    let home = Home::new();
    let mut old = home.serve();
    old.kill();
    assert!(home.path.join("hall.sock").exists());
    assert!(home.greeting().is_none());
    let _new = home.serve();
    assert!(home.greeting().is_some());
}

#[test]
fn a_home_that_others_can_open_is_refused() {
    let home = Home::new();
    make_dir(&home.path, 0o755);
    refused(&home, "mode 0700");
    assert_eq!(mode(&home.path), 0o755);
}

#[test]
fn a_link_as_home_is_refused() {
    let home = Home::new();
    let target = home.path.with_file_name("target");
    make_dir(&target, 0o700);
    symlink(&target, &home.path).unwrap();
    refused(&home, "not a link");
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
}

#[test]
fn a_file_in_place_of_the_socket_is_refused_and_stays() {
    let home = Home::new();
    make_dir(&home.path, 0o700);
    let path = home.path.join("hall.sock");
    fs::write(&path, "mine").unwrap();
    refused(&home, "must be a socket");
    assert_eq!(fs::read_to_string(&path).unwrap(), "mine");
}

#[test]
fn a_log_with_a_wide_mode_or_a_link_is_refused() {
    let home = Home::new();
    make_dir(&home.path, 0o700);
    let path = home.path.join("serve.log");
    fs::write(&path, "").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    refused(&home, "mode 0600");

    let target = home.path.with_file_name("target");
    fs::rename(&path, &target).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&target, &path).unwrap();
    refused(&home, "not a link");
}

#[test]
fn a_long_path_names_the_repair() {
    let mut home = Home::new();
    home.path = home.path.join("long".repeat(40));
    refused(&home, "Set HALL_HOME to a shorter one");
}

#[test]
fn a_path_with_control_signs_is_printed_as_codes() {
    let mut home = Home::new();
    home.path.set_file_name("a\u{1b}[2J\nb");
    make_dir(&home.path, 0o755);
    refused(&home, "a\\u{1b}[2J\\u{a}b");
}

#[test]
fn another_command_gets_one_right_command() {
    let home = Home::new();
    for (args, command) in [
        (&["server"][..], "hall help"),
        (&["serve", "now"][..], "hall serve"),
        (&["--help", "now"][..], "hall help"),
        (&["--version", "now"][..], "hall help"),
    ] {
        let result = home.run(args);
        assert_eq!(result.status.code(), Some(2));
        assert!(text(&result.stderr).contains(&format!("Use: {command}")));
        assert_eq!(text(&result.stderr).matches("Use: hall ").count(), 1);
    }
    assert!(!home.path.exists());
}

fn local_output(home: &Home, args: &[&str]) -> Vec<u8> {
    let stop = home.stop_on_drop();
    let result = output(home.command(args).env("PATH", home.dir().join("bin")));
    assert!(!home.path.exists(), "{args:?} made a hall home");
    assert!(
        !home.dir().join(".hall").exists(),
        "{args:?} made a default home"
    );
    assert_eq!(
        result.status.code(),
        Some(0),
        "{args:?}: {}",
        text(&result.stderr)
    );
    assert!(
        result.stderr.is_empty(),
        "{args:?}: {}",
        text(&result.stderr)
    );
    drop(stop);
    result.stdout
}

#[test]
fn help_opens_with_the_first_use() {
    let home = Home::new();
    home.stand_in("/usr/bin/false");
    let stdout = local_output(&home, &["help"]);
    let help = text(&stdout);
    let mut lines = help.lines();
    for expected in [
        r#"hall ask "Question?""#,
        "5 agents of Claude Code answer your question together, vote, and give one result. If only Codex is ready, Codex answers.",
        r#"More: --dir . (let them read this folder), --option "TEXT" (your own choice), --format NAME, --starts N (a limit)."#,
        "Report a fault: https://github.com/dean0x/townhall/issues",
        "",
        "Seat commands:",
        "  hall join <seat-word> [--family <name>]",
    ] {
        assert_eq!(lines.next(), Some(expected));
    }
    assert!(help.contains("\nOther commands:\n  hall open "));
}

#[test]
fn each_help_form_prints_the_same_text_without_a_home() {
    let home = Home::new();
    home.stand_in("/usr/bin/false");
    let base = local_output(&home, &[]);
    for word in ["help", "--help", "-h"] {
        let stdout = local_output(&home, &[word]);
        assert_eq!(stdout.len(), base.len(), "{word}");
        let first_difference = stdout.iter().zip(&base).position(|(a, b)| a != b);
        assert_eq!(first_difference, None, "{word}: byte offset");
    }
}

#[test]
fn each_version_flag_prints_the_workspace_version_without_a_home() {
    let home = Home::new();
    home.stand_in("/usr/bin/false");
    let expected = format!("hall {}\n", env!("CARGO_PKG_VERSION"));
    for word in ["--version", "-V"] {
        let stdout = local_output(&home, &[word]);
        assert_eq!(text(&stdout), expected, "{word}");
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::process::Command;

    use super::support::wait_until;

    use super::*;

    fn access(path: &Path, rule: &str) {
        let result = output(Command::new("/bin/chmod").args(["+a", rule]).arg(path));
        assert!(result.status.success(), "{}", text(&result.stderr));
    }

    fn entries(path: &Path) -> String {
        let result = output(Command::new("/bin/ls").arg("-lde").arg(path));
        text(&result.stdout).to_owned()
    }

    #[test]
    fn concurrent_starts_open_one_home_with_a_clear_access_list() {
        let home = Home::new();
        access(
            home.path.parent().unwrap(),
            "everyone allow read,file_inherit,directory_inherit",
        );
        concurrent_starts(&home);
        for path in [&home.path, &home.path.join("serve.log")] {
            assert!(!entries(path).contains(" allow "), "{}", entries(path));
        }
    }

    #[test]
    fn an_access_list_that_lets_others_in_is_refused() {
        let home = Home::new();
        make_dir(&home.path, 0o700);
        access(&home.path, "everyone allow read");
        refused(&home, "an access list lets others use");
    }

    #[test]
    fn an_attribute_can_not_hide_the_access_list_of_a_file() {
        let mut home = Home::new();
        home.path.set_file_name("state\nnext");
        make_dir(&home.path, 0o700);
        let path = home.path.join("serve.log");
        fs::write(&path, "").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        access(&path, "everyone allow read");
        let mark = output(
            Command::new("/usr/bin/xattr")
                .args(["-w", "hall-test", "value"])
                .arg(&path),
        );
        assert!(mark.status.success());
        refused(&home, "an access list lets others use");
    }

    #[test]
    fn a_deny_entry_stops_nothing() {
        let home = Home::new();
        make_dir(&home.path, 0o700);
        access(&home.path, "everyone deny delete");
        let _process = home.serve();
    }

    /// The same calls that a read-only sandbox of an agent refuses.
    #[test]
    fn a_sandbox_gets_a_clear_text_and_starts_nothing() {
        const RULES: &str = "(version 1)(allow default)(deny network*)(deny file-write*)(allow file-write* (literal \"/dev/null\"))";
        let sandboxed = |home: &Home| {
            let mut command = Command::new("/usr/bin/sandbox-exec");
            command.env_clear().env("HALL_HOME", &home.path).args([
                "-p",
                RULES,
                env!("CARGO_BIN_EXE_hall"),
                "serve",
            ]);
            output(&mut command)
        };
        let home = Home::new();
        {
            let _process = home.serve();
            let result = sandboxed(&home);
            assert_eq!(result.status.code(), Some(5));
            assert_eq!(
                text(&result.stderr),
                "The sandbox of this session blocks the hall. Nothing was saved.\n"
            );
        }
        assert!(wait_until(|| home.greeting().is_none()));
        let result = sandboxed(&home);
        assert_eq!(result.status.code(), Some(5), "{}", text(&result.stderr));
        assert!(
            text(&result.stderr).contains("sandbox"),
            "{}",
            text(&result.stderr)
        );
        assert!(home.greeting().is_none());
    }
}
