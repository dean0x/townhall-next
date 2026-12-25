use super::*;
use std::fs::TryLockError;

use serde_json::json;

const TIME: Duration = Duration::from_secs(10);

fn strings(args: Vec<OsString>) -> Vec<String> {
    args.into_iter()
        .map(|arg| arg.into_string().unwrap())
        .collect()
}

#[test]
fn claude_gets_exactly_these_arguments() {
    let dir = Path::new("/work/a b");
    let args = |reads| strings(Program::Claude.args("opus", dir, reads));
    let expected = |tools| {
        [
            "-p",
            "--restricted",
            "--strict-mcp-config",
            "--permission-mode",
            "dontAsk",
            "--no-session-persistence",
            "--tools",
            tools,
            "--model",
            "opus",
            "--output-format",
            "json",
        ]
    };
    assert_eq!(args(true), expected("Read,Grep,Glob"));
    assert_eq!(args(false), expected(""));
}

#[test]
fn codex_gets_exactly_these_arguments() {
    let dir = Path::new("/work/a b");
    let mut expected = vec![
        "exec",
        "-c",
        "web_search=\"disabled\"",
        "-c",
        "agents.enabled=false",
        "-c",
        "project_doc_max_bytes=0",
        "-c",
        "allow_login_shell=false",
        "-c",
        "shell_environment_policy.inherit=\"core\"",
        "-c",
        "shell_environment_policy.ignore_default_excludes=false",
        "--disable",
        "apps",
        "--disable",
        "plugins",
        "--disable",
        "multi_agent",
        "--disable",
        "image_generation",
        "--disable",
        "browser_use",
        "--disable",
        "computer_use",
        "--disable",
        "hooks",
        "-s",
        "read-only",
        "--ephemeral",
        "--ignore-user-config",
        "--skip-git-repo-check",
        "--json",
        "-o",
        "/dev/null",
        "-C",
        "/work/a b",
        "-",
    ];
    for reads in [true, false] {
        assert_eq!(
            strings(Program::Codex.args("default", dir, reads)),
            expected
        );
    }
    expected.truncate(expected.len() - 1);
    expected.extend(["-m", "gpt-9", "-"]);
    assert_eq!(strings(Program::Codex.args("gpt-9", dir, true)), expected);
}

#[test]
fn the_environment_has_only_the_named_values() {
    let get = |name: &str| match name {
        "LC_ALL" => None,
        "PATH" => Some("bin:/usr/bin::/opt/a b:./x".into()),
        name => Some(format!("value of {name}").into()),
    };
    let shared = ["HOME", "USER", "LOGNAME", "SHELL", "LANG", "TMPDIR"];
    for (program, own) in [
        (Program::Claude, ["CLAUDE_CONFIG_DIR", "ANTHROPIC_API_KEY"]),
        (Program::Codex, ["CODEX_HOME", "OPENAI_API_KEY"]),
    ] {
        let mut expected = vec![("PATH".to_owned(), "/usr/bin:/opt/a b".to_owned())];
        expected.extend(
            shared
                .iter()
                .chain(&own)
                .map(|name| ((*name).to_owned(), format!("value of {name}"))),
        );
        let found: Vec<_> = program
            .environment(get)
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value.into_string().unwrap()))
            .collect();
        assert_eq!(found, expected);
    }
    let relative = |name: &str| (name == "PATH").then(|| OsString::from("bin:"));
    assert!(Program::Codex.environment(relative).is_empty());
}

#[test]
fn a_program_is_found_only_in_an_absolute_folder() {
    let temp = tempfile::tempdir().unwrap();
    let make = |folder: &str, mode| {
        let folder = temp.path().join(folder);
        fs::create_dir(&folder).unwrap();
        let file = folder.join("claude");
        fs::write(&file, "").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
        folder
    };
    let (plain, right) = (make("plain", 0o600), make("right", 0o700));
    let folder = temp.path().join("folder");
    fs::create_dir_all(folder.join("claude")).unwrap();
    let path = join_paths([plain, folder, right.clone()]).unwrap();
    assert_eq!(
        Program::Claude.find(Some(&path)),
        Some(right.join("claude"))
    );
    assert_eq!(Program::Codex.find(Some(&path)), None);
    assert_eq!(Program::Claude.find(None), None);

    // The same program through a path that starts at the work folder of this test.
    let up = "../".repeat(std::env::current_dir().unwrap().components().count());
    let relative = format!("{up}{}", right.to_str().unwrap().trim_start_matches('/'));
    assert!(Path::new(&relative).join("claude").is_file());
    assert_eq!(Program::Claude.find(Some(OsStr::new(&relative))), None);
}

#[test]
fn a_model_name_can_not_be_a_flag_a_key_or_a_word() {
    let long = "m".repeat(64);
    for name in [
        "opus",
        "default",
        "9",
        "claude-opus-5[1m]",
        "a/b:c_d.e",
        &long,
    ] {
        assert!(is_model(name), "{name}");
    }
    let too_long = "m".repeat(65);
    let key = format!("{}{}", "sk-", "z".repeat(20));
    for name in [
        "",
        "-m",
        "--dangerous",
        "[a]",
        ".",
        "a b",
        "a\nb",
        "a;b",
        "a$b",
        "a=b",
        "é",
        "aé",
        &too_long,
        &key,
        "t9m1-s3-q8xw3mrt",
    ] {
        assert!(!is_model(name), "{name}");
    }
}

fn event(value: Value) -> Result<(), Failure> {
    Reader::new(Form::Agent(Program::Codex)).line(value.to_string().as_bytes())
}

#[test]
fn an_event_of_another_tool_ends_the_program() {
    for kind in ["item.started", "item.updated", "item.completed"] {
        for item in [
            json!({"id":"item_1","type":"tool_call","tool":"exec"}),
            json!({"id":"item_1","type":"command_execution","command":"ls"}),
            json!({"id":"item_1","type":"agent_message","text":"pass"}),
        ] {
            assert_eq!(event(json!({"type":kind,"item":item})), Ok(()));
        }
        for (item, name) in [
            (
                json!({"id":"item_2","type":"web_search","query":"","action":{"type":"other"}}),
                "web_search",
            ),
            (
                json!({"type":"mcp_tool_call","server":"mail"}),
                "mcp_tool_call",
            ),
            (json!({"type":"collab_tool_call"}), "collab_tool_call"),
            (
                json!({"type":"tool_call","tool":"apps.search"}),
                "apps.search",
            ),
            (json!({"type":"tool_call"}), "no type"),
            (json!({"type":"file_change"}), "file_change"),
            (json!({"type":"something_new"}), "something_new"),
            (json!({"type":7}), "no type"),
            (Value::Null, "no type"),
        ] {
            assert_eq!(
                event(json!({"type":kind,"item":item})),
                Err(Failure::Event(name.into())),
                "{kind}"
            );
        }
    }
    for kind in ["thread.started", "turn.started", "turn.completed"] {
        assert_eq!(event(json!({"type":kind})), Ok(()));
    }
    assert_eq!(
        event(json!({"type":"session.resumed"})),
        Err(Failure::Event("session.resumed".into()))
    );
    for kind in ["turn.failed", "error"] {
        assert!(matches!(
            event(json!({"type":kind})),
            Err(Failure::Program(_))
        ));
    }
    for line in ["", "hello", "[]", "\"turn.started\"", "{"] {
        assert_eq!(
            Reader::new(Form::Agent(Program::Codex)).line(line.as_bytes()),
            Err(Failure::Event("no JSON object".into())),
            "{line}"
        );
    }
}

/// Run a script file with the shell of the system.
struct Script {
    temp: tempfile::TempDir,
    halt: Halt,
}

impl Script {
    fn new(text: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("script"), text).unwrap();
        Self {
            temp,
            halt: Halt::default(),
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.temp.path().join(name)
    }

    fn start(
        &self,
        form: Form,
        time: Duration,
        lock: Option<File>,
    ) -> (mpsc::Receiver<Report>, Option<File>) {
        let (send, receive) = mpsc::channel();
        let tool = Tool {
            program: Program::Claude,
            path: "/bin/sh".into(),
            env: vec![("PATH", "/usr/bin:/bin".into())],
        };
        let launch = Launch {
            tool: &tool,
            args: vec![self.file("script").into()],
            dir: self.temp.path(),
            card: "The card.\n".into(),
            time,
            form,
        };
        let lock = start(launch, lock, self.halt.clone(), move |report| {
            drop(send.send(report));
        });
        (receive, lock.unwrap())
    }

    fn run(&self, form: Form) -> Report {
        let (report, _) = self.start(form, TIME, None);
        report.recv_timeout(2 * TIME).unwrap()
    }
}

fn agent(program: Program, text: &str) -> Report {
    Script::new(text).run(Form::Agent(program))
}

#[test]
fn codex_is_done_only_after_a_completed_turn() {
    const ANSWER: &str = r#"
echo '{"type":"thread.started","thread_id":"x"}'
echo '{"type":"item.completed","item":{"type":"agent_message","text":"First."}}'
echo '{"type":"item.completed","item":{"type":"agent_message","text":"pass"}}'
"#;
    const DONE: &str = r#"
echo '{"type":"turn.completed","usage":{"input_tokens":18179,"cached_input_tokens":6656,"output_tokens":68}}'
"#;
    let whole = agent(Program::Codex, &format!("cat >/dev/null{ANSWER}{DONE}"));
    assert_eq!(whole.result, Ok("pass".into()));
    assert_eq!((whole.tokens, whole.price), (Some(18247), None));
    let open = agent(Program::Codex, ANSWER);
    assert_eq!(
        open.result,
        Err(Failure::Program(
            "The program ended with exit 0 and no full answer.".into()
        ))
    );
    let failed = agent(Program::Codex, &format!("{ANSWER}{DONE}exit 4\n"));
    assert_eq!(
        failed.result,
        Err(Failure::Program(
            "The program ended with exit 4 and no full answer.".into()
        ))
    );
    assert_eq!(agent(Program::Codex, DONE).result, Err(Failure::Empty));
}

#[test]
fn claude_is_done_only_with_one_right_result() {
    let right = json!({"type":"result","subtype":"success","is_error":false,"result":"pass",
        "usage":{"input_tokens":3,"cache_creation_input_tokens":20,"cache_read_input_tokens":100,"output_tokens":7},
        "total_cost_usd":0.25});
    let run = |value: &Value, end: &str| {
        agent(
            Program::Claude,
            &format!("cat <<'END'\n{value}\nEND\n{end}\n"),
        )
    };
    let report = run(&right, "");
    assert_eq!(report.result, Ok("pass".into()));
    assert_eq!((report.tokens, report.price), (Some(130), Some(0.25)));
    assert!(run(&right, "exit 1").result.is_err());
    assert!(run(&right, "echo '{}'").result.is_err());
    for (key, value) in [
        ("type", json!("other")),
        ("subtype", json!("error_max_turns")),
        ("is_error", json!(true)),
        ("is_error", Value::Null),
        ("result", json!(7)),
    ] {
        let mut wrong = right.clone();
        wrong[key] = value;
        assert!(
            matches!(run(&wrong, "").result, Err(Failure::Program(_))),
            "{key}"
        );
    }
    let mut empty = right.clone();
    empty["result"] = json!(" \n");
    assert_eq!(run(&empty, "").result, Err(Failure::Empty));
}

#[test]
fn an_error_line_is_short_safe_and_has_no_key() {
    let shown = |text: &str| last_error(text.as_bytes());
    assert_eq!(shown(" \n"), None);
    assert_eq!(
        shown("No \u{1b}[31mlogin"),
        Some("No \\u{1b}[31mlogin".into())
    );
    assert_eq!(shown(&"x".repeat(300)), Some("x".repeat(200)));
    // A key after the shown part must also stop the line.
    let key = format!("{}{}{}", "x".repeat(300), " sk-", "z".repeat(20));
    assert_eq!(shown(&key), None);
    assert_eq!(shown("bad word t9m1-s3-q8xw3mrt"), None);

    let failed = agent(
        Program::Claude,
        "echo first >&2\necho 'No login.' >&2\nexit 3\n",
    );
    assert_eq!(
        failed.result,
        Err(Failure::Program(
            "The program ended with exit 3 and no full answer. Its last error line: No login."
                .into()
        ))
    );
}

#[test]
fn output_above_a_limit_ends_the_program() {
    // Below the limit of the whole output, but above that of a line.
    let line = "head -c 2000000 /dev/zero | tr '\\0' x\n";
    let errors = "yes >&2 &\nwait\n";
    let all = "yes '{\"type\":\"turn.started\"}' &\nwait\n";
    for text in [line, errors, all] {
        let report = agent(Program::Codex, text);
        assert_eq!(report.result, Err(Failure::Size), "{text}");
    }
}

fn wait_for(file: &Path) -> String {
    let end = Instant::now() + TIME;
    while Instant::now() < end {
        if let Ok(text) = fs::read_to_string(file)
            && text.ends_with('\n')
        {
            return text;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("no {}", file.display());
}

fn is_locked(file: &Path) -> bool {
    matches!(
        File::open(file).unwrap().try_lock(),
        Err(TryLockError::WouldBlock)
    )
}

#[test]
fn the_end_of_a_program_ends_its_children_but_its_lock_stays_with_the_caller() {
    // The first script ends by itself, the second at its time limit, the third at a halt.
    for (n, end) in ["", "wait\n", "wait\n"].into_iter().enumerate() {
        let script = Script::new(&format!(
            "sleep 60 &\necho $! >child.new\nmv child.new child\n{end}"
        ));
        let path = script.file("lock");
        let lock = File::create(&path).unwrap();
        lock.try_lock().unwrap();
        let time = if n == 1 { Duration::from_secs(1) } else { TIME };
        let (report, lock) = script.start(Form::Text, time, Some(lock));
        // A later program must not get the lock.
        let other = Script::new("sleep 60\n");
        let (ended, none) = other.start(Form::Text, 2 * TIME, None);
        assert!(none.is_none());
        let child = wait_for(&script.file("child"));
        let child = Pid::from_raw(child.trim().parse().unwrap()).unwrap();
        if n > 0 {
            assert!(is_locked(&path), "{n}");
        }
        if n == 2 {
            script.halt.one.store(true, Ordering::Relaxed);
        }
        let report = report.recv_timeout(TIME).unwrap();
        let expected = [Failure::Empty, Failure::Time, Failure::Halted];
        assert_eq!(report.result.as_ref(), Err(&expected[n]));
        assert_eq!(report.time >= Duration::from_secs(1), n == 1, "{n}");
        assert!(report.time < Duration::from_secs(5), "{n}");
        let end = Instant::now() + TIME;
        while rustix::process::test_kill_process(child).is_ok() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(rustix::process::test_kill_process(child).is_err(), "{n}");
        assert!(is_locked(&path), "{n}");
        drop(lock);
        assert!(!is_locked(&path), "{n}");
        assert!(ended.try_recv().is_err(), "{n}");
        other.halt.one.store(true, Ordering::Relaxed);
        assert!(ended.recv_timeout(TIME).is_ok());
    }
}
