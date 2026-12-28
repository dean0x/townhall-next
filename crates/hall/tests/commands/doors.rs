use std::collections::BTreeSet;
use std::fs;
use std::process::Output;

use crate::{Home, Value, answer, code, json, open, output, run, say, say_output, without_clock};

pub const MARKS: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_SESSION_ID",
    "AI_AGENT",
    "CODEX_THREAD_ID",
    "CODEX_SESSION_ID",
    "CODEX_VERSION",
    "CODEX_CI",
    "CODEX_TOOL_CALL_ID",
    "CODEX_SANDBOX",
    "CODEX_SANDBOX_NETWORK_DISABLED",
];

fn field(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("Missing text field."))
}

fn second(home: &Home) -> Value {
    json(
        &home.run(&[
            "open",
            "decision",
            "Which door should open?",
            "--seats",
            "3",
            "--json",
        ]),
        0,
    )["data"]
        .clone()
}

fn rows(home: &Home) -> i64 {
    rusqlite::Connection::open_with_flags(
        home.path.join("hall.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .and_then(|db| db.query_row("SELECT count(*) FROM entry", [], |row| row.get(0)))
    .unwrap_or_else(|error| panic!("{error}"))
}

pub fn controls<'a>(talk: &'a str, ruling: &'a str) -> [Vec<&'a str>; 5] {
    [
        vec!["order", "Check the hinge.", "--talk", talk],
        vec!["rule", ruling, "A"],
        vec!["stop", talk],
        vec!["silent", talk, "s3"],
        vec!["run", talk, "--claude", "opus=1"],
    ]
}

#[test]
fn each_command_uses_the_expected_door() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let opened = open(&home);
    let other = second(&home);
    let talk = field(&opened["talk"]);
    let lead = field(&opened["lead"]);
    let seat = field(&opened["seats"][0]["word"]);
    let ruling = format!("{talk}-o0");
    let cap = code(&home, seat);
    let free = [
        (vec!["help"], 0),
        (vec!["format"], 0),
        (vec!["join", seat], 0),
        (vec!["next", seat], 0),
        (vec!["read", seat, "1"], 0),
        (vec!["say", &cap, "pass"], 0),
        (
            vec![
                "open",
                "decision",
                "Which shelf holds the map?",
                "--seats",
                "3",
            ],
            0,
        ),
        (vec!["due", talk], 0),
        (vec!["watch", talk], 0),
        (vec!["result", talk], 3),
        (vec!["why", talk], 0),
        (vec!["serve"], 0),
        (vec!["verify", talk], 0),
        // An agent can not use it, so no program starts.
        (vec!["ask", "Which lamp is on?"], 2),
    ];
    let control = controls(talk, &ruling);
    let lead_only = ["due", talk, "--words"];
    let terminal = ["serve", "--stop"];
    let help = run(&home, &["help"], 0);
    let actual: BTreeSet<_> = help
        .lines()
        .filter_map(|line| {
            line.strip_prefix("  hall ")?
                .split_ascii_whitespace()
                .next()
        })
        .collect();
    let table: BTreeSet<_> = free
        .iter()
        .map(|(args, _)| args[0])
        .chain(control.iter().map(|args| args[0]))
        .chain([lead_only[0], terminal[0]])
        .collect();
    assert_eq!(actual, table);

    let before = without_clock(run(&home, &["due", talk, "--json"], 0));
    let count = rows(&home);
    for args in control
        .iter()
        .map(Vec::as_slice)
        .chain([lead_only.as_slice()])
    {
        for proof in [
            None,
            Some("not-a-word"),
            Some(field(&other["lead"])),
            Some(seat),
            Some(&cap),
        ] {
            let mut command = home.command(args);
            if let Some(proof) = proof {
                command.args(["--lead", proof]);
            }
            let response = output(&mut command);
            let text = answer(&response, if proof.is_none() { 5 } else { 2 });
            if let Some(proof) = proof {
                assert!(!text.contains(proof));
            }
        }
    }
    run(&home, &terminal, 5);
    assert_eq!(
        without_clock(run(&home, &["due", talk, "--json"], 0)),
        before
    );
    assert_eq!(rows(&home), count);

    for (args, exit) in free {
        let marked = output(home.command(&args).env("AI_AGENT", ""));
        answer(&marked, exit);
    }
    let text = run(
        &home,
        &["order", "Check the hinge.", "--talk", talk, "--lead", lead],
        0,
    );
    assert!(text.contains("lead, agent"));
    let due = json(
        &home.run(&["due", talk, "--words", "--lead", lead, "--json"]),
        0,
    );
    let due_seat = field(&opened["seats"][1]["word"]);
    assert!(due["data"]["words"].to_string().contains(due_seat));
    // The door is open, and only then the runner looks for its program.
    let start = ["run", talk, "--claude", "opus=1", "--lead", lead];
    assert!(run(&home, &start, 2).contains("The program claude is in no"));
    let silent = ["silent", talk, "s3", "--lead", lead];
    assert!(run(&home, &silent, 0).contains("lead, agent"));
    assert!(run(&home, &["stop", talk, "--lead", lead], 0).contains("lead, agent"));
}

#[derive(Clone, Copy)]
enum Field {
    Format,
    Question,
    Option,
    Order,
    Stop,
    Rule,
    Answer,
    Head,
    JoinFamily,
    OpenFamily,
}

const FIELDS: &[Field] = &[
    Field::Format,
    Field::Question,
    Field::Option,
    Field::Order,
    Field::Stop,
    Field::Rule,
    Field::Answer,
    Field::Head,
    Field::JoinFamily,
    Field::OpenFamily,
];

struct Input<'a> {
    home: &'a Home,
    talk: &'a str,
    lead: &'a str,
    seat: &'a str,
    code: &'a str,
}

impl Field {
    fn name(self) -> &'static str {
        match self {
            Self::Format => "format name",
            Self::Question => "question",
            Self::Option => "option 1",
            Self::Order => "order",
            Self::Stop | Self::Rule => "reason",
            Self::Answer => "answer",
            Self::Head => "answer head",
            Self::JoinFamily | Self::OpenFamily => "family",
        }
    }

    fn send(self, input: &Input<'_>, value: &str, structured: bool) -> Output {
        let Input {
            home,
            talk,
            lead,
            seat,
            code,
        } = *input;
        let family = format!("{value}=1");
        let ruling = format!("{talk}-o0");
        let args = match self {
            Self::Format => vec!["open", value, "Which door?", "--seats", "3"],
            Self::Question => vec!["open", "decision", value, "--seats", "3"],
            Self::Option => vec![
                "open",
                "decision",
                "Which door?",
                "--seats",
                "3",
                "--option",
                value,
            ],
            Self::Order => vec!["order", value, "--talk", talk, "--lead", lead],
            Self::Stop => vec!["stop", talk, "--lead", lead, "--reason", value],
            Self::Rule => vec!["rule", &ruling, "A", "--lead", lead, "--reason", value],
            Self::Answer => vec!["say", code, "fact"],
            Self::Head => vec!["say", code, "fact", value],
            Self::JoinFamily => vec!["join", seat, "--family", value],
            Self::OpenFamily => vec![
                "open",
                "decision",
                "Which door?",
                "--seats",
                "3",
                "--family",
                &family,
            ],
        };
        let mut command = home.command(&args);
        if structured {
            command.arg("--json");
        }
        if matches!(self, Self::Answer) {
            say_output(&mut command, value)
        } else {
            output(&mut command)
        }
    }
}

fn absent(bytes: &[u8], value: &str) {
    assert!(
        !bytes
            .windows(value.len())
            .any(|part| part == value.as_bytes()),
        "A refused value was exposed."
    );
}

fn refused(input: &Input<'_>, field: Field, value: &str, kind: &str, expected: &str) {
    for structured in [false, true] {
        let result = field.send(input, value, structured);
        absent(&result.stdout, value);
        absent(&result.stderr, value);
        let parsed;
        let text = if structured {
            parsed = json(&result, 2);
            self::field(&parsed["text"])
        } else {
            answer(&result, 2)
        };
        assert!(
            text.starts_with(&format!("Not saved: {} {expected}", field.name())),
            "{}: {text}",
            field.name()
        );
        assert!(text.contains(kind), "{}: {text}", field.name());
    }
}

fn forms() -> Vec<(String, &'static str)> {
    let keys = [
        "PRIVATE KEY",
        "OPENSSH PRIVATE KEY",
        "RSA PRIVATE KEY",
        "EC PRIVATE KEY",
        "DSA PRIVATE KEY",
        "ENCRYPTED PRIVATE KEY",
        "PGP PRIVATE KEY BLOCK",
    ];
    let tokens = [
        ("AKIA", "Z", 16, "AWS access key"),
        ("ASIA", "8", 16, "AWS access key"),
        ("ghp_", "f", 36, "GitHub token"),
        ("gho_", "a", 36, "GitHub token"),
        ("ghu_", "b", 36, "GitHub token"),
        ("ghs_", "d", 36, "GitHub token"),
        ("ghr_", "c", 36, "GitHub token"),
        ("github_pat_", "_", 82, "GitHub token"),
        ("sk-", "z", 20, "API key"),
        ("AIza", "b", 35, "API key"),
        ("glpat-", "9", 20, "API key"),
        ("npm_", "f", 36, "API key"),
        ("xoxb-", "a", 20, "Slack token"),
        ("xoxp-", "b", 20, "Slack token"),
        ("xoxa-", "c", 20, "Slack token"),
        ("xoxr-", "d", 20, "Slack token"),
        ("xoxs-", "e", 20, "Slack token"),
    ];
    keys.into_iter()
        .map(|key| (format!("{} {key}{}", "-----BEGIN", "-----"), "private key"))
        .chain(tokens.into_iter().map(|(prefix, signs, length, kind)| {
            (format!("{prefix}{}", signs.repeat(length)), kind)
        }))
        .collect()
}

fn check_files(home: &Home, values: &[&str], except_words: bool) {
    let files = fs::read_dir(&home.path).unwrap_or_else(|error| panic!("{error}"));
    for file in files {
        let file = file.unwrap_or_else(|error| panic!("{error}"));
        let name = file.file_name();
        for value in values {
            absent(name.as_encoded_bytes(), value);
        }
        if file.file_type().is_ok_and(|kind| kind.is_file())
            && !(except_words && name.to_string_lossy().ends_with(".words"))
        {
            let bytes = fs::read(file.path()).unwrap_or_else(|error| panic!("{error}"));
            for value in values {
                absent(&bytes, value);
            }
        }
    }
}

#[test]
fn known_text_forms_leave_no_saved_value() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let opened = open(&home);
    let seat = field(&opened["seats"][0]["word"]);
    let input = Input {
        home: &home,
        talk: field(&opened["talk"]),
        lead: field(&opened["lead"]),
        seat,
        code: &code(&home, seat),
    };
    let before = rows(&home);
    let forms = forms();
    for (value, kind) in &forms {
        refused(&input, Field::Answer, value, kind, "looks like");
    }
    for &field in FIELDS {
        let (value, kind) = &forms[7];
        refused(&input, field, value, kind, "looks like");
    }
    assert_eq!(rows(&home), before);
    check_files(
        &home,
        &forms
            .iter()
            .map(|(value, _)| value.as_str())
            .collect::<Vec<_>>(),
        false,
    );
}

#[test]
fn act_codes_in_text_leave_the_card_unused() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let opened = open(&home);
    let seat = field(&opened["seats"][0]["word"]);
    let input = Input {
        home: &home,
        talk: field(&opened["talk"]),
        lead: field(&opened["lead"]),
        seat,
        code: &code(&home, seat),
    };
    let before = rows(&home);
    let value = input.code.to_ascii_uppercase();
    for &field in FIELDS {
        refused(&input, field, &value, "an act code", "contains");
    }
    let no_word = Input {
        lead: "invalid",
        ..input
    };
    refused(&no_word, Field::Order, &value, "an act code", "contains");
    assert_eq!(rows(&home), before);
    assert!(say(&home, input.code, &["fact"], "The latch works.", 0).starts_with("Saved as e"));
    assert_eq!(rows(&home), before + 1);
}

#[test]
fn words_in_text_leave_the_card_unused() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let opened = open(&home);
    let other = second(&home);
    let seat = field(&opened["seats"][0]["word"]);
    let input = Input {
        home: &home,
        talk: field(&opened["talk"]),
        lead: field(&opened["lead"]),
        seat,
        code: &code(&home, seat),
    };
    let words = [
        seat,
        field(&opened["seats"][1]["word"]),
        input.lead,
        field(&other["seats"][0]["word"]),
    ];
    let before = rows(&home);
    for word in words {
        let mixed = format!("The meter reports {} today.", word.to_ascii_uppercase());
        refused(&input, Field::Answer, word, "seat or lead word", "contains");
        refused(
            &input,
            Field::Answer,
            &mixed,
            "seat or lead word",
            "contains",
        );
    }
    let upper = seat.to_ascii_uppercase();
    for &field in FIELDS {
        refused(&input, field, &upper, "seat or lead word", "contains");
    }
    assert_eq!(rows(&home), before);
    check_files(&home, &words, true);

    let (base, tag) = seat
        .rsplit_once('-')
        .unwrap_or_else(|| panic!("No word tag."));
    let wrong_tag = if tag == "00000000" {
        "11111111"
    } else {
        "00000000"
    };
    let normal = format!("The meter labels are {base}-{wrong_tag} and tnotours-s1-{tag}.");
    assert!(say(&home, input.code, &["fact"], &normal, 0).starts_with("Saved as e"));
    assert_eq!(rows(&home), before + 1);
}
