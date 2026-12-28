#[path = "commands/doors.rs"]
mod doors;
#[path = "commands/formats.rs"]
mod formats;
#[path = "commands/seal.rs"]
mod seal;
mod support;
#[path = "commands/terminal.rs"]
mod terminal;

use std::ffi::OsString;
use std::io::{Seek, Write};
use std::os::unix::ffi::OsStringExt;
use std::process::Output;

use serde_json::Value;
use support::{Home, output, text};

fn answer(out: &Output, exit: i32) -> &str {
    assert_eq!(out.status.code(), Some(exit), "{out:?}");
    if exit == 0 {
        assert!(out.stderr.is_empty(), "{out:?}");
        text(&out.stdout)
    } else {
        assert!(out.stdout.is_empty(), "{out:?}");
        text(&out.stderr)
    }
}

fn json(out: &Output, exit: i32) -> Value {
    let value: Value =
        serde_json::from_str(answer(out, exit)).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(value["exit"], exit);
    value
}

fn say(home: &Home, code: &str, head: &[&str], body: &str, exit: i32) -> String {
    answer(
        &say_output(home.command(&["say", code]).args(head), body),
        exit,
    )
    .to_owned()
}

fn say_output(command: &mut std::process::Command, body: &str) -> Output {
    let mut input = tempfile::tempfile().unwrap_or_else(|error| panic!("{error}"));
    input
        .write_all(body.as_bytes())
        .unwrap_or_else(|error| panic!("{error}"));
    input.rewind().unwrap_or_else(|error| panic!("{error}"));
    support::output_with_input(command, input.into())
}

/// An answer without the seconds that are left, because they change with the clock.
fn without_clock(text: String) -> String {
    let Some((start, rest)) = text.split_once("\"left\":") else {
        return text;
    };
    format!(
        "{start}{}",
        rest.trim_start_matches(|c: char| c.is_ascii_digit())
    )
}

fn run(home: &Home, args: &[&str], exit: i32) -> String {
    answer(&home.run(args), exit).to_owned()
}

fn code(home: &Home, word: &str) -> String {
    json(&home.run(&["next", "--json", word]), 0)["data"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("The card has no act code."))
        .to_owned()
}

fn open(home: &Home) -> Value {
    json(
        &home.run(&[
            "--json",
            "open",
            "--seats",
            "3",
            "decision",
            "Where should we keep the cache?",
            "--option",
            "Use one server.",
            "--option",
            "Use a local copy.",
            "--option",
            "Keep two copies.",
            "--ruling",
            "--family",
            "red=1",
            "--stay",
        ]),
        0,
    )["data"]
        .clone()
}

#[test]
fn open_accepts_one_family_for_each_of_51_seats() {
    let home = Home::new();
    let _server = home.serve();
    let names: Vec<_> = (1..=51).map(|n| format!("family-{n}")).collect();
    let mut command = home.command(&["--json", "open", "decision", "Which road?", "--seats", "51"]);
    for name in &names {
        command.arg("--family").arg(format!("{name}=1"));
    }

    let opened = json(&output(&mut command), 0);
    let seats = opened["data"]["seats"].as_array().unwrap();
    let families: Vec<_> = seats.iter().map(|seat| seat["family"].as_str()).collect();
    assert_eq!(
        families,
        names
            .iter()
            .map(|name| Some(name.as_str()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_pass_saves_without_waiting_for_input_or_saving_it() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let opened = open(&home);
    let act = |i: usize| code(&home, opened["seats"][i]["word"].as_str().unwrap());

    let (reader, writer) = std::io::pipe().unwrap();
    let out =
        support::output_with_input(&mut home.command(&["say", &act(0), "Pass."]), reader.into());
    assert!(answer(&out, 0).starts_with("Saved as e"));
    drop(writer);

    let marker = "This pass must not keep the reason.";
    let saved = say(&home, &act(1), &["pass"], marker, 0);
    assert!(saved.starts_with("Saved as e"));
    assert!(!saved.contains(marker));
    assert!(!saved.contains("reason"));
    for file in std::fs::read_dir(&home.path).unwrap() {
        let file = file.unwrap();
        if file.file_type().unwrap().is_file() {
            let bytes = std::fs::read(file.path()).unwrap();
            assert!(
                !bytes
                    .windows(marker.len())
                    .any(|slice| slice == marker.as_bytes())
            );
        }
    }
    let db = rusqlite::Connection::open(home.path.join("hall.db")).unwrap();
    let rows: u32 = db
        .query_row(
            "SELECT count(*) FROM entry WHERE act = 'say' AND kind = 'pass'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 2);
    assert!(run(&home, &["help"], 0).contains("A pass takes no reason."));
}

#[test]
fn wrong_arguments_name_the_place_without_repeating_values() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let mut missed = Vec::new();
    for (args, place) in [
        (&["next"][..], "seat word"),
        (&["next", "word", "private-value"][..], "Too many"),
        (&["next", "word", "--wait", "--wait"][..], "--wait"),
        (&["join", "word", "--family"][..], "--family"),
        (&["open", "decision", "private-value"][..], "--seats"),
        (
            &[
                "open",
                "decision",
                "private-value",
                "--seats",
                "private-value",
            ][..],
            "--seats",
        ),
        (&["open", "--seats", "3"][..], "format"),
        (&["read", "seat", "private-value"][..], "page or entry"),
        (&["why", "tabcd", "private-value"][..], "entry"),
        (&["order", "private-value"][..], "--talk"),
        (
            &[
                "order",
                "private-value",
                "--talk",
                "tabcd",
                "--retire",
                "private-value",
            ][..],
            "--retire",
        ),
        (&["rule", "tabcd", "A"][..], "talk and run"),
        (&["rule", "tabcd-o0", "private-value"][..], "option"),
        (&["silent", "tabcd", "private-value"][..], "seat such as"),
        (&["silent", "tabcd"][..], "seat"),
        (&["due", "tabcd", "--lead", "private-value"][..], "--words"),
        (
            &["run", "tabcd", "--claude", "private-value"][..],
            "--claude",
        ),
        (&["say", "code"][..], "kind"),
        (
            &["say", "code", "score", "--", "--because", "e1"][..],
            "before --",
        ),
    ] {
        let out = home.run(args);
        let error = text(&out.stderr);
        if out.status.code() != Some(2)
            || !error
                .lines()
                .next()
                .is_some_and(|line| line.contains(place))
            || error.contains("private-value")
            || error.matches("Use: hall ").count() != 1
            || !out.stdout.is_empty()
        {
            missed.push((args[0], place, out.status.code()));
        }
    }
    assert!(missed.is_empty(), "Missing refusals: {missed:?}");
    assert!(!home.path.exists());
}

#[test]
fn non_utf8_and_unknown_names_have_safe_diagnostics() {
    let home = Home::new();
    let invalid = output(
        home.command(&["next", "--json"])
            .arg(OsString::from_vec(vec![0xff])),
    );
    assert!(
        json(&invalid, 2)["text"]
            .as_str()
            .unwrap()
            .contains("UTF-8")
    );
    let long = format!("--bad\x1b[2J{}", "x".repeat(100));
    let unknown = run(&home, &["next", "seat", &long], 2);
    assert!(unknown.contains("--bad\\u{1b}[2J"), "{unknown}");
    assert!(!unknown.contains(&"x".repeat(48)));
    assert!(!unknown.contains('\x1b'));
    let error = run(&home, &["bad\nname"], 2);
    assert!(error.contains("bad\\u{a}name"), "{error}");
    assert!(error.contains("Use: hall help"), "{error}");
}

#[test]
fn diagnostics_name_only_the_argument_place() {
    let home = Home::new();
    let lead = "TABCD-LEAD-01234567";
    let seat = "tabcd-s3-87654321";
    let act = "TABCD-S3-1.2-O0.0-01234567";
    let inline = format!("--lead={lead}");
    let flag = format!("--{act}");
    for (args, first) in [
        (
            &["order", "Use the east room.", "--talk", "tabcd", &inline][..],
            "Unknown flag '--lead'.",
        ),
        (&["next", "seat", &flag][..], "Unknown flag."),
        (&[seat][..], "Unknown command."),
        (&[act][..], "Unknown command."),
        (&["next", "seat", lead][..], "Too many arguments."),
    ] {
        for as_json in [false, true] {
            let mut command = home.command(&[]);
            if as_json {
                command.arg("--json");
            }
            let out = output(command.args(args));
            let message = answer(&out, 2);
            let value;
            let diagnostic = if as_json {
                value = json(&out, 2);
                value["text"]
                    .as_str()
                    .unwrap_or_else(|| panic!("Expected diagnostic text."))
            } else {
                message
            };
            assert_eq!(diagnostic.lines().next(), Some(first));
            assert!(
                ![lead, seat, act]
                    .iter()
                    .any(|value| diagnostic.contains(value))
            );
        }
    }
    assert!(!home.path.exists());
}

#[test]
fn the_flag_end_marks_a_text_argument() {
    let home = Home::new();
    let _server = home.serve();
    let text = run(
        &home,
        &["open", "--seats", "3", "decision", "--", "--other"],
        0,
    );
    assert!(text.starts_with("Opened "));
}

#[test]
fn seat_commands_do_not_start_the_process() {
    let mut starts = Vec::new();
    for args in [
        &["join", "tabcd-s1-invalid"][..],
        &["next", "tabcd-s1-invalid"][..],
        &["read", "tabcd-s1-invalid", "1"][..],
        &["say", "tabcd-s1-1.1-o0.0-00000000", "pass"][..],
    ] {
        let home = Home::new();
        let _stop = home.stop_on_drop();
        let out = home.run(args);
        if home.path.exists() || home.path.join("hall.sock").exists() {
            starts.push(args[0]);
        } else {
            assert!(answer(&out, 5).contains("Run hall serve."));
        }
    }
    assert!(
        starts.is_empty(),
        "These commands opened a home or a socket: {starts:?}"
    );
}

#[test]
fn a_talk_runs_from_open_to_the_ruling() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let opened = open(&home);
    let talk = opened["talk"].as_str().unwrap();
    let lead = opened["lead"].as_str().unwrap();
    let words = [0, 1, 2].map(|i| opened["seats"][i]["word"].as_str().unwrap());
    assert_eq!(opened["seats"][0]["family"], "red");
    assert!(run(&home, &["serve"], 0).starts_with("The hall is open:"));
    assert!(run(&home, &["watch"], 0).contains(talk));
    assert!(
        run(
            &home,
            &[
                "open",
                "decision",
                "Where should we keep the cache?",
                "--seats",
                "3"
            ],
            3
        )
        .contains(talk)
    );
    assert!(run(&home, &["result", talk], 3).contains(talk));
    let denied = run(&home, &["due", talk, "--words"], 5);
    assert!(denied.contains(talk));
    let due = json(
        &home.run(&["due", "--words", "--lead", lead, talk, "--json"]),
        0,
    );
    let due_words = due["data"]["words"].as_array().unwrap();
    assert_eq!(due_words.len(), 3);
    assert!(
        words
            .iter()
            .all(|word| due_words.iter().any(|entry| entry["word"] == *word))
    );
    assert!(
        run(
            &home,
            &[
                "run", talk, "--claude", "small=1", "--codex", "small=2", "--lead", lead
            ],
            2
        )
        .contains("The program claude is in no absolute folder of PATH.")
    );
    for word in words {
        assert!(run(&home, &["join", "--family", "red", word], 0).contains(word));
    }
    assert!(run(&home, &["read", words[0], "1"], 0).contains("cache"));
    assert!(run(&home, &["read", words[0], "e1"], 0).contains("cache"));
    let stale = code(&home, words[0]);
    assert!(
        run(
            &home,
            &[
                "order",
                "Use an existing machine.",
                "--talk",
                talk,
                "--lead",
                lead
            ],
            0
        )
        .contains("lead, agent")
    );
    let refusal = say(&home, &stale, &["fact"], "A stale fact.", 4);
    assert!(refusal.contains(&format!("hall next {}", words[0])));
    assert!(!refusal.contains("A stale fact."));
    assert!(!refusal.contains("WORD"));
    // The line of a refusal works as the end of a command.
    let refusal = say(&home, &code(&home, words[0]), &["wrong"], "A view.", 2);
    let (line, next) = refusal
        .split_once("put your text on standard input:\n")
        .and_then(|(_, rest)| rest.split_once('\n'))
        .unwrap();
    assert_eq!(next, format!("Run hall next {}.\n", words[0]));
    let head: Vec<_> = line.split(' ').collect();
    assert_eq!(head, ["fact"]);
    for (i, word) in words.into_iter().enumerate() {
        let text = say(
            &home,
            &code(&home, word),
            &head,
            &format!("Meter {i} has one reading."),
            0,
        );
        assert!(text.starts_with("Saved as e"), "{text}");
    }
    for word in words {
        assert!(run(&home, &["say", &code(&home, word), "pass"], 0).starts_with("Saved"));
    }
    let card = run(&home, &["next", words[0]], 0);
    let fact = card
        .lines()
        .find_map(|line| {
            let (id, _) = line.split_once(" s2 | Meter 1")?;
            Some(id)
        })
        .unwrap();
    let scores = ["score", "A=5", "B=2", "C=8", "--because", fact];
    let saved = say(
        &home,
        &code(&home, words[0]),
        &scores,
        "A local copy works offline.\n",
        0,
    );
    assert!(saved.contains("A=5 B=2 C=8"), "{saved}");
    let kept = run(&home, &["say", &code(&home, words[0]), "Pass."], 0);
    assert!(kept.contains("The vote stays: "), "{kept}");
    let list = ["A:", "5", "B:", "2", "C:", "8"];
    for (word, head) in [(words[1], &scores[..4]), (words[2], &list)] {
        let saved = run(&home, &[&["say", &code(&home, word)][..], head].concat(), 0);
        assert!(saved.contains("A=5 B=2 C=8"), "{saved}");
    }
    for word in words {
        run(&home, &["say", &code(&home, word), "pass"], 0);
    }
    for word in words {
        run(
            &home,
            &["say", &code(&home, word), "score", "A=5", "B=2", "C=8"],
            0,
        );
    }
    let result = json(&home.run(&["result", talk, "--json"]), 0);
    assert!(
        result["text"].as_str().unwrap().contains("no ruling yet"),
        "{result}"
    );
    assert!(
        run(
            &home,
            &["rule", &format!("{talk}-o1"), "A", "--lead", lead],
            3
        )
        .contains("current run")
    );
    assert!(
        run(
            &home,
            &["rule", &format!("{talk}-o0"), "none", "--lead", lead],
            0
        )
        .contains("lead, agent")
    );
    assert!(run(&home, &["result", talk], 0).contains(": RULED none."));
    assert!(!run(&home, &["why", talk], 0).is_empty());
    assert!(run(&home, &["why", talk, "e1"], 0).contains("cache"));
    assert!(run(&home, &["watch", "--follow", talk], 0).contains(talk));
    assert!(run(&home, &["verify", talk], 0).contains("Checked 1 talk"));
}

#[tokio::test]
async fn watch_exits_quietly_if_its_output_pipe_closes() {
    use std::io::Read;
    use std::process::Stdio;
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;
    use tokio::time::timeout;

    let home = Home::new();
    support::make_dir(&home.path, 0o700);
    let listener =
        UnixListener::bind(home.path.join("hall.sock")).unwrap_or_else(|error| panic!("{error}"));
    let mut child = support::Process(
        home.command(&["watch", "--follow"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|error| panic!("{error}")),
    );
    drop(child.0.stdout.take());
    timeout(Duration::from_secs(3), async {
        let (socket, _) = listener
            .accept()
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        let mut peer = BufReader::new(socket);
        peer.get_mut()
            .write_all(b"{\"protocol\":3,\"version\":\"test\"}\n")
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        let mut line = String::new();
        assert_ne!(
            peer.read_line(&mut line)
                .await
                .unwrap_or_else(|error| panic!("{error}")),
            0
        );
        line.clear();
        assert_ne!(
            peer.read_line(&mut line)
                .await
                .unwrap_or_else(|error| panic!("{error}")),
            0
        );
        let request: Value = serde_json::from_str(&line).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(request["call"]["op"], "watch");
        assert_eq!(request["call"]["follow"], true);
        peer.get_mut()
            .write_all(b"{\"exit\":0,\"text\":\"A talk is open.\",\"more\":true}\n")
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        line.clear();
        assert_eq!(
            peer.read_line(&mut line)
                .await
                .unwrap_or_else(|error| panic!("{error}")),
            0
        );
    })
    .await
    .unwrap_or_else(|_| panic!("The client did not close the connection."));
    assert!(child.wait().success());
    let mut errors = String::new();
    child
        .0
        .stderr
        .take()
        .unwrap_or_else(|| panic!("No error stream."))
        .read_to_string(&mut errors)
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(errors.is_empty(), "{errors}");
    let listener = listener
        .into_std()
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
}

#[test]
fn stopping_an_absent_process_does_not_create_the_home() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    assert_eq!(
        run(&home, &["serve", "--stop"], 5),
        "The hall is not open. There is nothing to stop.\n"
    );
    assert!(!home.path.exists());
}

#[test]
fn a_stop_uses_the_lead_word_and_refuses_unsaved_acts() {
    let home = Home::new();
    let _server = home.serve();
    let opened = open(&home);
    let talk = opened["talk"].as_str().unwrap();
    let lead = opened["lead"].as_str().unwrap();
    let word = opened["seats"][0]["word"].as_str().unwrap();
    run(&home, &["join", word], 0);
    let code = code(&home, word);
    let wrong = json(
        &home.run(&["stop", talk, "--lead", "not-a-word", "--json"]),
        2,
    );
    assert!(!wrong.to_string().contains("not-a-word"));
    let message = run(
        &home,
        &[
            "stop",
            "--lead",
            lead,
            "--reason",
            "Wait for a meter.",
            talk,
        ],
        0,
    );
    assert!(message.contains("lead, agent"));
    let ended = "This talk ended: STOPPED.\nYour seat is finished. Stop here.\n";
    assert_eq!(run(&home, &["say", &code, "pass"], 6), ended);
    let other = opened["seats"][1]["word"].as_str().unwrap();
    assert_eq!(run(&home, &["join", other], 6), ended);
    let marked = output(home.command(&["serve", "--stop"]).env("AI_AGENT", ""));
    assert!(answer(&marked, 5).contains("Use a terminal"));
    assert!(run(&home, &["next", "--wait", word], 0).contains(talk));
}

#[test]
fn verify_reports_damage_with_exit_one() {
    let home = Home::new();
    let _server = home.serve();
    let opened = open(&home);
    let talk = opened["talk"].as_str().unwrap();
    let db = rusqlite::Connection::open(home.path.join("hall.db")).unwrap();
    db.execute("UPDATE talk SET tail_sum = zeroblob(32)", [])
        .unwrap();
    assert!(run(&home, &["verify"], 1).contains(&format!("{talk}: damaged.")));
}

#[test]
fn each_view_of_a_talk_with_damaged_rows_names_the_check_and_another_talk_goes_on() {
    let home = Home::new();
    let server = home.serve();
    let bad = open(&home);
    let other = ["open", "decision", "Which way?", "--seats", "3", "--json"];
    let good = json(&home.run(&other), 0)["data"].clone();
    // A process that runs has the talk in memory, so the damage counts from the next start.
    drop(server);
    let talk = bad["talk"].as_str().unwrap();
    let db = rusqlite::Connection::open(home.path.join("hall.db")).unwrap();
    let damage = "UPDATE entry SET at = at + 1 WHERE talk = ?1 AND n = 1";
    assert_eq!(db.execute(damage, [talk]).unwrap(), 1);
    drop(db);

    let _server = home.serve();
    let word = bad["seats"][0]["word"].as_str().unwrap();
    for args in [
        &["next", word][..],
        &["read", word, "1"],
        &["result", talk],
        &["result", talk, "--details"],
        &["why", talk],
        &["watch", talk],
    ] {
        let shown = run(&home, args, 5);
        assert_eq!(
            shown, "This talk has damaged rows. Run hall verify.\n",
            "{args:?}"
        );
    }
    let word = good["seats"][0]["word"].as_str().unwrap();
    say(&home, &code(&home, word), &["pass"], "", 0);
}
