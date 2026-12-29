use super::*;
use std::collections::BTreeSet;
use std::io::Cursor;

#[test]
fn help_parser_and_process_list_the_same_commands() {
    let help = help();
    let visible: Vec<_> = help
        .lines()
        .filter_map(|line| {
            line.strip_prefix("  hall ")?
                .split_ascii_whitespace()
                .next()
                .map(str::to_owned)
        })
        .collect();
    assert_eq!(visible.len(), SPECS.len());
    assert_eq!(visible[..4], ["join", "next", "read", "say"]);
    let mut commands: BTreeSet<_> = visible.into_iter().collect();
    assert_eq!(
        help.lines()
            .find(|line| line.starts_with("Other commands:"))
            .unwrap(),
        "Other commands:"
    );
    assert!(help.contains("\nOther commands:\n  hall ask "));
    // The client answers these commands itself.
    assert!(commands.remove("help") && commands.remove("format") && commands.remove("ask"));
    assert_eq!(commands, door::command_names());
    for spec in SPECS {
        let args = [spec.word, "--not-a-flag"].map(OsString::from);
        let (answer, _) = parse(&args, &mut io::empty(), false);
        assert!(
            answer
                .err()
                .is_some_and(|error| error.text.contains(&format!("Use: hall {}", spec.word)))
        );
    }
}

#[test]
fn text_answers_refuse_terminal_input_without_reading() {
    let mut unreadable = Cursor::new(b"This should not be read.");
    assert_eq!(
        body(&mut unreadable, true, &["fact"]).err().as_deref(),
        Some("Put the answer text on standard input. Use a pipe or a here-document.")
    );
    assert_eq!(unreadable.position(), 0);
    let ballots: [&[&str]; 7] = [
        &["pass"],
        &["Pass."],
        &["**pass**"],
        &["score", "A=5", "B=8"],
        &["A=5,", "B=8"],
        &["A:", "5", "B:", "8"],
        &["number", "14"],
    ];
    for head in ballots {
        assert_eq!(body(&mut unreadable, true, head).as_deref(), Ok(""));
        assert_eq!(unreadable.position(), 0);
    }
}

#[test]
fn a_list_of_facts_can_have_spaces_after_its_commas() {
    let line = "say code score --because e4, e5 , e6 A=8 B=3";
    let args: Vec<_> = line.split(' ').map(OsString::from).collect();
    let (result, _) = parse(&args, &mut io::empty(), false);
    let Ok(Action::Send(Command::Say { head, .. })) = result else {
        panic!("The command is refused.");
    };
    let right = ["score", "A=8", "B=3", "--because", "e4,", "e5", ",", "e6"];
    assert_eq!(head, right);
}

#[test]
fn the_groups_of_the_same_go_with_the_numbers() {
    let line = "say code score A=8 B=3 C=1 D=2 --same A=C, B=D";
    let args: Vec<_> = line.split(' ').map(OsString::from).collect();
    let (result, _) = parse(&args, &mut io::empty(), false);
    let Ok(Action::Send(Command::Say { head, .. })) = result else {
        panic!("The command is refused.");
    };
    let right = ["score", "A=8", "B=3", "C=1", "D=2", "--same", "A=C,", "B=D"];
    assert_eq!(head, right);
}

#[test]
fn a_pipe_is_read_for_a_score_but_not_for_a_pass() {
    let mut input = Cursor::new(b"This option costs less.");
    for pass in ["pass", "Pass.", "PASS", "**pass**"] {
        assert_eq!(body(&mut input, false, &[pass]).as_deref(), Ok(""));
        assert_eq!(input.position(), 0);
    }
    assert_eq!(
        body(&mut input, false, &["score", "A=5", "B=8"]).as_deref(),
        Ok("This option costs less.")
    );
    assert_eq!(input.position(), 23);
}

#[test]
fn standard_input_accepts_one_mebibyte_but_not_one_more_byte() {
    let exact = vec![b'x'; 1_048_576];
    let longer = vec![b'x'; 1_048_577];
    assert!(
        body(&mut exact.as_slice(), false, &["fact"]).is_ok_and(|body| body.len() == 1_048_576)
    );
    let mut input = Cursor::new(&longer);
    assert_eq!(
        body(&mut input, false, &["fact"]).err().as_deref(),
        Some("Standard input is too long.")
    );
    let mut input = Cursor::new(vec![b'x'; 1_048_578]);
    assert!(body(&mut input, false, &["fact"]).is_err());
    assert_eq!(input.position(), 1_048_577);
}

#[test]
fn standard_input_refuses_non_utf8() {
    assert_eq!(
        body(&mut [0xff].as_slice(), false, &["fact"])
            .err()
            .as_deref(),
        Some("Standard input is not UTF-8.")
    );
}

#[test]
fn the_width_and_the_seats_of_an_open_go_out_as_they_stand() {
    let sent = |more: &[&str]| {
        let args = [&["open", "decision", "Where?", "--seats", "2"], more].concat();
        let args: Vec<_> = args.into_iter().map(OsString::from).collect();
        match parse(&args, &mut io::empty(), false).0 {
            Ok(Action::Send(Command::Open { seats, width, .. })) => (seats, width),
            _ => panic!("This opens no talk."),
        }
    };
    assert_eq!(sent(&[]), (2, None));
    // The process decides if the numbers are right.
    for width in [0, 1, 50, 51] {
        assert_eq!(sent(&["--width", &width.to_string()]), (2, Some(width)));
    }
}

#[test]
fn the_number_of_groups_goes_out_as_it_stands() {
    let groups = |more: &[&str]| {
        let args = [&["open", "decision", "Where?", "--seats", "9"], more].concat();
        let args: Vec<_> = args.into_iter().map(OsString::from).collect();
        match parse(&args, &mut io::empty(), false).0 {
            Ok(Action::Send(Command::Open { groups, .. })) => Ok(groups),
            Err(error) => Err(error.text),
            Ok(_) => panic!("This opens no talk."),
        }
    };
    assert_eq!(groups(&[]), Ok(None));
    // The process decides if the number is right.
    for n in [0, 1, 3, 400] {
        assert_eq!(groups(&["--groups", &n.to_string()]), Ok(Some(n)));
    }
    for wrong in ["two", "-1", "70000"] {
        let error = groups(&["--groups", wrong]);
        assert!(error.is_err_and(|text| text.starts_with("Give a number for --groups.\n")));
    }
}

#[test]
fn a_ruling_takes_one_or_two_capital_letters_or_none() {
    let choice = |value: &str| {
        let args = ["rule", "tabcd-o0", value].map(OsString::from);
        match parse(&args, &mut io::empty(), false).0 {
            Ok(Action::Send(Command::Rule { choice, .. })) => Ok(choice.map(|id| id.to_string())),
            Err(error) => Err(error.text),
            Ok(_) => panic!("This is not a ruling."),
        }
    };
    assert_eq!(choice("B"), Ok(Some("B".into())));
    assert_eq!(choice("AN"), Ok(Some("AN".into())));
    assert_eq!(choice("none"), Ok(None));
    for wrong in ["b", "A1", "AAA"] {
        assert!(choice(wrong).is_err_and(|text| text.contains("Give an option letter or none.")));
    }
}

#[test]
fn a_runner_has_a_width_of_its_own_only_if_the_line_names_one() {
    let width = |more: &[&str]| {
        let args = [&["run", "tabcd", "--claude", "opus=9"], more].concat();
        let args: Vec<_> = args.into_iter().map(OsString::from).collect();
        match parse(&args, &mut io::empty(), false).0 {
            Ok(Action::Carry(Options { width, .. })) => Ok(width),
            Err(error) => Err(error.text),
            Ok(_) => panic!("This runs no talk."),
        }
    };
    assert_eq!(width(&[]), Ok(None));
    for n in [1, 50] {
        assert_eq!(width(&["--width", &n.to_string()]), Ok(Some(n)));
    }
    for wrong in ["0", "51"] {
        let error = width(&["--width", wrong]);
        assert!(
            error.is_err_and(|text| text.starts_with("Give a number from 1 to 50 for --width.\n"))
        );
    }
}

#[test]
fn a_result_is_short_until_the_line_asks_for_the_details() {
    let details = |line: &str| {
        let args: Vec<_> = line.split(' ').map(OsString::from).collect();
        match parse(&args, &mut io::empty(), false).0 {
            Ok(Action::Send(Command::Result { details, json, .. })) => (details, json),
            _ => panic!("This is not a result."),
        }
    };
    assert_eq!(details("result tabcd"), (false, false));
    assert_eq!(details("result tabcd --details"), (true, false));
    assert_eq!(details("result --details tabcd --json"), (true, true));
    assert!(help().contains("\nhall result shows a result to read in one minute. Add --details for all points and full texts. hall why shows each entry.\n"));
}

#[test]
fn only_plain_terminal_results_change_the_request_bytes() {
    let encode = |line: &str, source, terminal| {
        let args: Vec<_> = line.split_ascii_whitespace().map(OsString::from).collect();
        let Ok(Action::Send(call)) = parse(&args, &mut io::empty(), false).0 else {
            panic!("This is not a result.");
        };
        serde_json::to_string(&result_view(call, source, terminal)).unwrap()
    };
    const SHORT: &str = r#"{"op":"result","talk":"tabcd","json":false,"details":false,"same":[]}"#;
    for (source, terminal) in [
        (Source::Agent, true),
        (Source::Terminal, false),
        (Source::Relay, true),
    ] {
        assert_eq!(encode("result tabcd", source, terminal), SHORT);
    }
    assert_eq!(
        encode("result tabcd", Source::Terminal, true),
        r#"{"op":"result","talk":"tabcd","json":false,"details":false,"same":[],"person":true}"#
    );
    for (args, expected) in [
        (
            "result tabcd --details",
            r#"{"op":"result","talk":"tabcd","json":false,"details":true,"same":[]}"#,
        ),
        (
            "result tabcd --json",
            r#"{"op":"result","talk":"tabcd","json":true,"details":false,"same":[]}"#,
        ),
        (
            "result tabcd --same A=B",
            r#"{"op":"result","talk":"tabcd","json":false,"details":false,"same":["A=B"]}"#,
        ),
    ] {
        assert_eq!(encode(args, Source::Terminal, true), expected);
    }
}

#[test]
fn help_names_what_run_details_show() {
    assert!(help().contains("\nWith hall run, --details lists each seat in the plan. It shows all faults and each saved, refused or late answer.\n"));
}

#[test]
fn help_says_what_the_result_shows_for_each_group() {
    assert!(help().contains("\nAdd --groups 2 or --groups 3 to hall open for blind groups. The result shows the top option or the middle number of each group.\n"));
}

#[test]
fn a_join_has_two_or_more_letters_in_the_line_and_on_the_wire() {
    let joins = |line: &str| {
        let args: Vec<_> = line.split(' ').map(OsString::from).collect();
        match parse(&args, &mut io::empty(), false).0 {
            Ok(Action::Send(Command::Result { same, .. })) => {
                Ok(same.iter().map(ToString::to_string).collect::<Vec<_>>())
            }
            Err(error) => Err(error.text),
            Ok(_) => panic!("This is not a result."),
        }
    };
    let right = joins("result tabcd --same D=C --details --same A=B=AA");
    assert_eq!(right, Ok(vec!["C=D".into(), "A=B=AA".into()]));
    assert_eq!(joins("result tabcd"), Ok(Vec::new()));
    let refusal = "Give two or more letters for --same, with = between them, for example C=D.\nUse: hall result <talk> [--details] [--same <C=D>]";
    for wrong in ["C", "C=", "c=d", "C,D", "C=D;", "C=e4"] {
        let line = format!("result tabcd --same {wrong}");
        assert_eq!(joins(&line), Err(refusal.into()), "{wrong}");
        let call = serde_json::json!({"op":"result", "talk":"tabcd", "same":[wrong]});
        assert!(serde_json::from_value::<Command>(call).is_err(), "{wrong}");
    }
    // The runner shows no joined view.
    let error = joins("run tabcd --claude opus=1 --same C=D");
    assert!(error.is_err_and(|text| text.starts_with("Unknown flag '--same'.")));
}

#[test]
fn the_help_names_each_flag_that_the_parser_takes() {
    for spec in SPECS {
        let shown: BTreeSet<_> = spec
            .form
            .split(['[', ']', ' '])
            .filter(|word| word.starts_with("--"))
            .collect();
        let taken: BTreeSet<_> = spec.flags.iter().map(|(flag, _)| *flag).collect();
        assert_eq!(shown, taken, "{}", spec.word);
    }
}

#[test]
fn no_codex_keeps_the_seats_and_their_order() {
    let args = [
        "run",
        "tabcd",
        "--codex",
        "default=2",
        "--claude",
        "opus=1",
        "--codex",
        "small=1",
        "--claude",
        "haiku=2",
        "--no-codex",
    ]
    .map(OsString::from);
    let models = |args: &[OsString]| match parse(args, &mut io::empty(), false).0 {
        Ok(Action::Carry(options)) => options
            .models
            .into_iter()
            .map(|(program, model, n)| format!("{} {model} {n}", program.name()))
            .collect::<Vec<_>>(),
        _ => panic!("The line has no models."),
    };
    assert_eq!(
        models(&args[..10]),
        [
            "claude opus 1",
            "claude haiku 2",
            "codex default 2",
            "codex small 1"
        ]
    );
    assert_eq!(
        models(&args),
        [
            "claude opus 1",
            "claude haiku 2",
            "claude opus 1",
            "claude haiku 1",
            "claude opus 1"
        ]
    );
}

#[test]
fn all_ask_flags_in_help_are_recognized() {
    let spec = SPECS.iter().find(|spec| spec.word == "ask").unwrap();
    let mut names: BTreeSet<_> = BTreeSet::new();
    for word in spec
        .form
        .split(['[', ']', ' '])
        .filter(|word| word.starts_with("--"))
    {
        let values = [Some(word), Some("sample")];
        assert!(
            fields(spec, values.into_iter(), &mut false).is_ok(),
            "{word}"
        );
        names.insert(word);
    }
    assert!(names.is_superset(&BTreeSet::from([
        "--starts",
        "--details",
        "--no-codex",
        "--lead"
    ])));
}

#[test]
fn a_question_on_standard_input_has_a_bound_and_no_terminal_read() {
    let args = ["ask", "-"].map(OsString::from);
    let mut input = Cursor::new(b"Leave this unread.");
    let answer = parse(&args, &mut input, true).0.err().unwrap();
    assert!(
        answer
            .text
            .starts_with("Put the question on standard input.")
    );
    assert_eq!(input.position(), 0);
    for (input, start) in [
        (vec![b' '; LINE_CAP + 1], "Standard input is too long."),
        (vec![0xff], "Standard input is not UTF-8."),
        (b" \n".to_vec(), "Give a question."),
    ] {
        let answer = parse(&args, &mut input.as_slice(), false).0.err().unwrap();
        assert_eq!(answer.exit, 2);
        assert!(answer.text.starts_with(start));
    }
    let mut input: &[u8] = b"Which room?\n\n";
    let Ok(Action::Ask(ask)) = parse(&args, &mut input, false).0 else {
        panic!("The question was refused.");
    };
    assert_eq!(ask.question, "Which room?\n");
}

#[test]
fn an_unknown_ask_flag_does_not_repeat_an_argument() {
    let args = ["ask", "--unprinted-sample", "--json"].map(OsString::from);
    let (reply, json) = parse(&args, &mut io::empty(), false);
    assert!(json);
    let reply = reply.err().unwrap();
    assert_eq!(reply.exit, 2);
    assert!(reply.text.starts_with("Unknown flag."));
    assert!(!reply.text.contains("unprinted-sample"));
}
