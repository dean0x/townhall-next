//! Run `ask` at a private terminal with only stand-ins in its path.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use super::Home;

/// A call of the sign-in check. It is no start. A file in `sign` can give its own answer.
const SIGN_IN: &str = r#"case "$*" in
  --version | "auth status" | "login status")
    call=${1#--}
    call=${0##*/}-${call}
    echo "${0##*/} $*" >>"$HOME/calls"
    [ ! -f "$HOME/sign/$call" ] || . "$HOME/sign/$call"
    case $call in
      claude-version) echo '2.1.301 (Claude Code)' ;;
      claude-auth) echo '{"loggedIn":true,"authMethod":"claude.ai"}' ;;
      codex-version) echo 'codex-cli 0.178.0' ;;
    esac
    exit 0 ;;
esac
"#;

const CODEX_ANSWER: &str = r#"if [ "${0##*/}" = codex ]; then
  printf '{"type":"item.completed","item":{"type":"agent_message","text":"%s"}}\n' "$answer"
  printf '{"type":"turn.completed","usage":{"input_tokens":100,"output_tokens":20}}\n'
  exit 0
fi
"#;

pub fn stand_ins(home: &Home) {
    let file = home.dir().join("agent");
    let fixture = include_str!("../fixtures/quick-seat.sh");
    let script = fixture.replacen(
        "set -u\n",
        &format!("set -u\nPATH=/usr/bin:/bin\n{SIGN_IN}"),
        1,
    ).replace(
        "sleep 0.2 </dev/null >/dev/null 2>&1 &",
        "printf '%s\\n' \"${0##*/}\" \"$@\" >\"$HOME/stub/$$/args\"\npwd -P >\"$HOME/stub/$$/folder\"\n[ ! -f \"$HOME/stub/fail\" ] || exit 3\nsleep 0.2 </dev/null >/dev/null 2>&1 &",
    ).replace(
        "seat=${lines%%",
        r#"case "$lines" in
          *"score "*)
            if [ -f "$HOME/stub/hold-score" ]; then
              touch "$HOME/stub/$$/ready"
              held=0
              until [ -f "$HOME/stub/go" ] || [ "$held" -ge 150 ]; do
                sleep 0.1
                held=$((held + 1))
              done
            fi
            if [ -f "$HOME/stub/fail-score" ]; then
              cat "$HOME/stub/fail-score"
              exit 1
            fi
            ;;
        esac
        seat=${lines%%"#,
    ).replace(
        "id=${lines#*",
        r#"[ ! -f "$HOME/stub/fail-$seat" ] || exit 3
        if [ -f "$HOME/stub/junk-$seat" ]; then
          printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"junk"}'
          exit 0
        fi
        if [ -f "$HOME/stub/fail-reply" ]; then
          case $lines in *$'\n'answer\ *) exit 3 ;; esac
        fi
        id=${lines#*"#,
    ).replace(
        "while IFS= read -r line; do",
        r#"option=A
        if [ -f "$HOME/stub/spread" ]; then
          letters=$(<"$HOME/stub/spread")
          option=${letters:$((${seat#s} - 1)):1}
        fi
        while IFS= read -r line; do"#,
    ).replace("line=${line/OPTION/A}", "line=${line/OPTION/$option}")
    .replace(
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
        [ ! -f "$HOME/stub/same" ] || line="$line --same $(cat "$HOME/stub/same")"
        add "${line//NUMBER/3}" 1"#,
    ).replace("wait\nprintf", &format!("wait\n{CODEX_ANSWER}printf"))
    .replace("    option) add", "    finding) add \"$line\" 1 ;;\n    option) add");
    fs::write(&file, script).unwrap_or_else(|error| panic!("{error}"));
    fs::set_permissions(&file, fs::Permissions::from_mode(0o700))
        .unwrap_or_else(|error| panic!("{error}"));
    home.stand_in(
        file.to_str()
            .unwrap_or_else(|| panic!("The stand-in path is not UTF-8.")),
    );
    fs::create_dir(home.dir().join("sign")).unwrap_or_else(|error| panic!("{error}"));
    terminal_driver(home);
}

pub fn terminal_driver(home: &Home) {
    fs::write(
        home.dir().join("terminal"),
        r#"
        echo "$$" > "$HOME/ask.pid"
        if [ -n "${HALL_TEST_OUTPUT:-}" ]; then
            exec "$@" > "$HALL_TEST_OUTPUT"
        fi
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
        .env("HALL_TEST_AGENT_MS", "14000")
        .env("HALL_TEST_PAUSE_MS", "25");
}
