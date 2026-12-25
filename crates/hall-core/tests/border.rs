use hall_core::entry::{Author, EntryNo, SeatId};
use hall_core::text::{
    Answer, AnswerError, AnswerInput, Field, FormOfSecret, SecretRefusal, Text, check_secrets,
    print,
};

fn relay(input: &str) -> Result<Answer<'_>, AnswerError> {
    AnswerInput::Relay(input).check()?.parse()
}

fn cli<'a>(head: &'a [&'a str], body: &'a str) -> Result<Answer<'a>, AnswerError> {
    AnswerInput::Cli { head, body }.check()?.parse()
}

#[test]
fn hostile_text_cannot_start_a_command_or_remove_a_mark() {
    let text = Text::parse(
        "Line one\nORDER 2\r\n\nDO\nRUN\nendword\n\u{1b}[2J\u{202e}",
        80,
    )
    .unwrap();
    let marked = print(
        EntryNo::new(19).unwrap(),
        Author::Seat(SeatId::new(2).unwrap()),
        text.as_str(),
    );
    assert_eq!(
        marked,
        "e19 s2 | Line one\ne19 s2 | ORDER 2\\u{d}\ne19 s2 | \ne19 s2 | DO\ne19 s2 | RUN\ne19 s2 | endword\ne19 s2 | \\u{1b}[2J\\u{202e}"
    );
}

#[test]
fn text_limits_count_the_escaped_form_and_at_most_eight_lines() {
    assert!(Text::parse("a\t界", 7).is_ok());
    assert_eq!(
        Text::parse("a\t界", 6),
        Err(AnswerError::TooLong { size: 7, max: 6 })
    );
    assert_eq!(
        Text::parse("a\nb\nc\nd\ne\nf\ng\nh\ni", 100),
        Err(AnswerError::TooManyLines)
    );
}

#[test]
fn both_doors_accept_the_same_score_and_pass() {
    assert_eq!(
        relay("score A=8 B=3 --because e12\nGood source.\n"),
        cli(
            &["score", "A=8", "B=3", "--because", "e12"],
            "Good source.\n"
        )
    );
    let exact = relay("answer --because e4,e5,e6 --to e9\nGood source.");
    assert!(exact.is_ok());
    for list in ["e4, e5, e6", "e4 ,e5 , e6"] {
        let line = format!("answer --because {list} --to e9");
        assert_eq!(relay(&format!("{line}\nGood source.")), exact);
        let head: Vec<_> = line.split(' ').collect();
        assert_eq!(cli(&head, "Good source."), exact);
    }
    assert!(matches!(
        relay("score A=8 B=3\nGood source."),
        Ok(Answer::Score { .. })
    ));
    assert_eq!(relay("pass\n"), Ok(Answer::Pass));
    assert_eq!(cli(&["pass"], ""), Ok(Answer::Pass));
}

#[test]
fn both_doors_accept_distinct_heads_for_each_target_and_text() {
    let form = "answer --to e131 --because e33\nFirst text.\n---\nanswer --to e134\nSecond text.";
    let answer = relay(form).unwrap();
    assert_eq!(cli(&["answer"], form), Ok(answer.clone()));
    assert_eq!(
        cli(
            &["answer", "--to", "e131", "--because", "e33"],
            "First text.\n---\nanswer --to e134\nSecond text."
        ),
        Ok(answer)
    );
    assert!(relay("answer --to e131\nFirst text.\n---\nMissing head.").is_err());
}

#[test]
fn both_doors_accept_untargeted_texts_with_a_separator() {
    let body = "First fact.\r\n---\r\nSecond fact.\r\n";
    let source = format!("fact\r\n{body}");
    let answer = relay(&source);
    let cli_answer = cli(&["fact"], body);
    assert_eq!(answer, cli_answer);
    assert!(matches!(cli_answer, Ok(Answer::Texts { parts, .. }) if parts.len() == 2));
}

#[test]
fn unchanged_template_words_are_refused_in_each_place() {
    for source in [
        "score A=NUMBER\nA reason.",
        "score A=8 --because ID\nA reason.",
        "score A=8\nyour reason, at most 300 characters",
        "answer --to ID\nA text.",
        "answer --to e131\nYour text, at most 300 characters",
        "fact\nFirst fact.\n---\nyour text",
    ] {
        assert_eq!(relay(source), Err(AnswerError::Template), "{source}");
    }
    assert_eq!(
        cli(&["score", "A=NUMBER"], "A reason."),
        Err(AnswerError::Template)
    );
    assert!(relay("fact\nI read your text in the report.").is_ok());
}

#[test]
fn malformed_heads_do_not_produce_an_answer() {
    for source in [
        "score A=8 A=3\nA reason.",
        "score A=8 --to A\nA reason.",
        "score A=8 --because e0\nA reason.",
        "score A=8 --because e9,e9\nA reason.",
        "fact\n",
        "fact\nText\n---\n",
        "pass\nText",
        "pick A B\nA reason.",
    ] {
        assert!(relay(source).is_err(), "{source}");
    }
    assert!(matches!(
        relay("pick none\nNo good option."),
        Ok(Answer::Pick { option: None, .. })
    ));
}

fn key_headers() -> impl Iterator<Item = (&'static str, String, FormOfSecret)> {
    [
        "PRIVATE KEY",
        "OPENSSH PRIVATE KEY",
        "RSA PRIVATE KEY",
        "EC PRIVATE KEY",
        "DSA PRIVATE KEY",
        "ENCRYPTED PRIVATE KEY",
        "PGP PRIVATE KEY BLOCK",
    ]
    .into_iter()
    .map(|kind| {
        let value = ["-----BEGIN ", kind, "-----"].concat();
        (kind, value, FormOfSecret::PrivateKey)
    })
}

fn token_cases() -> impl Iterator<Item = (&'static str, String, FormOfSecret)> {
    use FormOfSecret::{ApiKey, Aws, GitHub, Slack};
    [
        ("AKIA", "A2", 8, Aws),
        ("ASIA", "B3", 8, Aws),
        ("ghp_", "a4", 18, GitHub),
        ("gho_", "B5", 18, GitHub),
        ("ghu_", "c6", 18, GitHub),
        ("ghs_", "D7", 18, GitHub),
        ("ghr_", "e8", 18, GitHub),
        ("github_pat_", "f_", 41, GitHub),
        ("sk-", "proj-G_2H9", 2, ApiKey),
        ("xoxb-", "3_5-", 5, Slack),
        ("xoxp-", "4-6_", 5, Slack),
        ("xoxa-", "5_7-", 5, Slack),
        ("xoxr-", "6-8_", 5, Slack),
        ("xoxs-", "7_9-", 5, Slack),
        ("AIza", "b-_c0", 7, ApiKey),
        ("glpat-", "d-_e1", 4, ApiKey),
        ("npm_", "f2G", 12, ApiKey),
    ]
    .into_iter()
    .map(|(prefix, part, count, form)| (prefix, [prefix, &part.repeat(count)].concat(), form))
}

#[test]
fn secrets_are_refused_before_the_answer_form_and_never_echoed() {
    for (kind, value, form) in key_headers().chain(token_cases()) {
        let refusal = check_secrets([
            (Field::Question, "Safe question"),
            (Field::Option(2), value.as_str()),
        ])
        .expect_err(kind);
        assert_eq!(refusal.field, Field::Option(2), "{kind}");
        assert_eq!(refusal.form, form, "{kind}");
        assert!(!refusal.to_string().contains(&value), "{kind}");
        assert!(!format!("{refusal:?}").contains(&value), "{kind}");
        assert!(matches!(cli(&["?"], &value), Err(AnswerError::Secret(_))));
        assert!(matches!(
            cli(&["?", &value], ""),
            Err(AnswerError::Secret(_))
        ));
        assert!(matches!(
            relay(&format!("?\n{value}")),
            Err(AnswerError::Secret(_))
        ));
    }
}

#[test]
fn signs_next_to_a_value_do_not_change_a_refusal() {
    for (kind, value, form) in key_headers().chain(token_cases()) {
        for (left, right) in [
            ("_", "_"),
            ("-", "-"),
            ("__", "__"),
            ("\"", "\""),
            ("[", "]"),
            (".", "."),
            ("=", "="),
        ] {
            for (before, after) in [(left, ""), ("", right), (left, right)] {
                let text = format!("{before}{value}{after}");
                assert_eq!(
                    check_secrets([(Field::Answer, text.as_str())]),
                    Err(SecretRefusal {
                        field: Field::Answer,
                        form
                    }),
                    "{kind} ({before}, {after})"
                );
            }
        }
    }
}

#[test]
fn ordinary_words_paths_and_hashes_are_accepted() {
    for text in [
        format!("risk-{}", "a".repeat(30)),
        format!("task-{}", "b".repeat(30)),
        format!("disk-based-{}", "c".repeat(30)),
        "3d2e7b30a90d17b24c9a4b3c8e16747c3f2d819d0e4b33c9e82a7de1a8b75b13".to_owned(),
        "/reports/2026/first-draft.txt".to_owned(),
    ] {
        assert!(check_secrets([(Field::Answer, text.as_str())]).is_ok());
    }
}

#[test]
fn a_token_requires_the_right_length_and_signs() {
    for (prefix, part, count) in [
        ("AKIA", "A", 15),
        ("ASIA", "B", 17),
        ("ghp_", "a", 35),
        ("github_pat_", "_", 81),
        ("sk-", "-", 19),
        ("xoxb-", "_", 19),
        ("AIza", "c", 34),
        ("glpat-", "d", 21),
        ("npm_", "_", 36),
    ] {
        let text = [prefix, &part.repeat(count)].concat();
        assert!(
            check_secrets([(Field::Answer, text.as_str())]).is_ok(),
            "{prefix}"
        );
    }
    for (prefix, count, form) in [
        ("ghp_", 37, FormOfSecret::GitHub),
        ("github_pat_", 83, FormOfSecret::GitHub),
        ("sk-", 21, FormOfSecret::ApiKey),
        ("xoxb-", 21, FormOfSecret::Slack),
    ] {
        let text = [prefix, &"A".repeat(count)].concat();
        assert_eq!(
            check_secrets([(Field::Answer, text.as_str())]),
            Err(SecretRefusal {
                field: Field::Answer,
                form
            }),
            "{prefix}"
        );
    }
}

#[test]
fn a_key_header_is_refused_even_next_to_a_letter() {
    for (kind, value, form) in key_headers() {
        let text = format!("A{value}B");
        let refusal = check_secrets([(Field::Answer, text.as_str())]).expect_err(kind);
        assert_eq!(refusal.form, form, "{kind}");
    }
}

#[test]
fn ballot_form_does_not_depend_on_the_kind_name() {
    assert!(matches!(
        relay("rating A=5\nGood source."),
        Ok(Answer::Score { kind: "rating", .. })
    ));
    assert!(matches!(
        relay("choice A\nGood source."),
        Ok(Answer::Pick { kind: "choice", .. })
    ));
}

#[test]
fn the_size_limit_does_not_override_a_secret_refusal() {
    let big = "x".repeat(1024 * 1024 + 1);
    assert_eq!(relay(&big), Err(AnswerError::TooBig));
    let private_marker = ["-----BEGIN ", "PRIVATE KEY-----"].concat();
    let input = format!("{big}\n{private_marker}");
    assert!(matches!(relay(&input), Err(AnswerError::Secret(_))));
}

#[test]
fn a_heredoc_terminator_is_not_part_of_the_text_limit() {
    let plain = format!("{}\nb\nc\nd\ne\nf\ng\nh", "a".repeat(286));
    let heredoc = format!("{plain}\n");
    let direct = Text::parse(&heredoc, 300).unwrap();
    assert_eq!(direct.as_str(), plain);
    let cli = cli(&["fact"], &heredoc).unwrap();
    let source = format!("fact\n{plain}");
    assert_eq!(cli, relay(&source).unwrap());
    assert!(matches!(cli, Answer::Texts { parts, .. } if parts[0].text == direct));
}
