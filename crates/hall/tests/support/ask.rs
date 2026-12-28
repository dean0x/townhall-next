//! Run `ask` at a private terminal with only stand-ins in its path.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use super::Home;

pub fn stand_ins(home: &Home) {
    let file = home.dir().join("agent");
    let fixture = include_str!("../fixtures/quick-seat.sh");
    let script = fixture.replacen(
        "set -u\n",
        "set -u\nPATH=/usr/bin:/bin\n",
        1,
    ).replace(
        "sleep 0.2 </dev/null >/dev/null 2>&1 &",
        "printf '%s\\n' \"${0##*/}\" \"$@\" >\"$HOME/stub/$$/args\"\n[ ! -f \"$HOME/stub/fail\" ] || exit 3\nsleep 0.2 </dev/null >/dev/null 2>&1 &",
    ).replace(
        "seat=${lines%%",
        r#"case "$lines" in
          *"score "*)
            if [ -f "$HOME/stub/hold-score" ]; then
              touch "$HOME/stub/$$/ready"
              sleep 15
            fi
            if [ -f "$HOME/stub/fail-score" ]; then
              cat "$HOME/stub/fail-score"
              exit 1
            fi
            ;;
        esac
        seat=${lines%%"#,
    ).replace(
        "add \"${line//NUMBER/3}\" 1",
        r#"if [ -f "$HOME/stub/draw" ]; then line=${line/B=NUMBER/B=9}; fi
        if [ -f "$HOME/stub/fail-last" ]; then
          if [ -f "$HOME/stub/$seat-voted" ]; then
            case $seat in s3|s4|s5)
              printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":""}'
              exit 0 ;;
            esac
          fi
          touch "$HOME/stub/$seat-voted"
        fi
        add "${line//NUMBER/3}" 1"#,
    );
    fs::write(&file, script).unwrap_or_else(|error| panic!("{error}"));
    fs::set_permissions(&file, fs::Permissions::from_mode(0o700))
        .unwrap_or_else(|error| panic!("{error}"));
    home.stand_in(
        file.to_str()
            .unwrap_or_else(|| panic!("The stand-in path is not UTF-8.")),
    );
    terminal_driver(home);
}

pub fn terminal_driver(home: &Home) {
    fs::write(
        home.dir().join("terminal"),
        r#"
        echo "$$" > "$HOME/ask.pid"
        if [ -n "${HALL_TEST_INPUT:-}" ]; then
            exec "$@" < "$HALL_TEST_INPUT"
        fi
        exec "$@"
    "#,
    )
    .unwrap_or_else(|error| panic!("{error}"));
}

pub fn terminal(home: &Home, args: &[&str]) -> Command {
    let launch = home.dir().join("terminal");
    let launch = launch
        .to_str()
        .unwrap_or_else(|| panic!("The terminal path is not UTF-8."));
    let hall = env!("CARGO_BIN_EXE_hall");
    let mut cmd = Command::new("/usr/bin/script");
    if cfg!(target_os = "macos") {
        cmd.args(["-qe", "/dev/null", "/bin/sh", launch, hall])
            .args(args);
    } else {
        let line = ["/bin/sh", launch, hall]
            .into_iter()
            .chain(args.iter().copied())
            .map(|arg| format!("'{}'", arg.replace('\'', "'\\''")))
            .collect::<Vec<_>>()
            .join(" ");
        cmd.args(["-qec", &line, "/dev/null"]);
    }
    environment(home, &mut cmd);
    cmd
}

pub fn environment(home: &Home, cmd: &mut Command) {
    let dir = home.dir();
    cmd.env_clear()
        .env("HOME", &dir)
        .env("HALL_HOME", &home.path)
        .env("PATH", dir.join("bin"))
        .env("TMPDIR", dir.join("tmp"))
        .env("SHELL", "/bin/sh")
        .env("HALL_TEST_AGENT_MS", "1500")
        .env("HALL_TEST_PAUSE_MS", "25");
}
