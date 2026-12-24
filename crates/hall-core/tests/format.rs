use std::time::Duration;

use hall_core::format::{Format, FormatError, Maximum, Need};

const SOURCE: &str = include_str!("../formats/decision.toml");

#[test]
fn built_in_format_carries_the_rules_for_the_panel_and_laps() {
    let format = Format::builtin("decision").unwrap();
    assert_eq!(format.source(), SOURCE);
    assert_eq!(format.limit(), Duration::from_secs(74 * 3600));
    assert_eq!(format.roles()["member"].panel_size(7), Some(7));
    assert_eq!(format.roles()["member"].panel_size(8), Some(5));
    assert_eq!(format.steps()[1].close.need, Need::Fixed(2));
    assert!(format.steps()[1].close.given);
    assert_eq!(
        format.steps()[3].brief.for_lap(2),
        Some("Answer the objections that are given to you. Say it if an objection is right.")
    );
    assert_eq!(format.steps()[3].say[1].lap, Some(2));
    assert_eq!(format.steps()[3].say[1].max, Maximum::Debts);
    assert_eq!(format.steps()[4].close.need.required(7), 4);
    assert_eq!(format.steps()[4].kind, format.steps()[2].kind);
    assert_eq!(format.steps()[4].say, format.steps()[2].say);
}

#[test]
fn changes_to_the_file_change_the_rules() {
    let source = SOURCE
        .replace("all_up_to = 7", "all_up_to = 6")
        .replace("panel     = 5", "panel     = 4")
        .replace("need = 2, given = true", "need = 3, given = false")
        .replace("need = \"half\"", "need = 5")
        .replace("lap = 2, kind = \"answer\"", "lap = 1, kind = \"answer\"")
        .replace("max = \"debts\"", "max = 11");
    let format = Format::parse(&source).unwrap();
    assert_eq!(format.roles()["member"].panel_size(7), Some(4));
    assert_eq!(format.steps()[1].close.need, Need::Fixed(3));
    assert!(!format.steps()[1].close.given);
    assert_eq!(format.steps()[3].say[1].lap, Some(1));
    assert_eq!(format.steps()[3].say[1].max, Maximum::Fixed(11));
    assert_eq!(format.steps()[4].close.need.required(7), 5);
}

#[test]
fn a_format_name_is_not_a_file_path() {
    assert!(matches!(
        Format::builtin("formats/decision.toml"),
        Err(FormatError::UnknownFormat)
    ));
}

#[test]
fn an_unknown_key_names_the_key_at_each_level() {
    for (from, to) in [
        ("version = 1", "version = 1\nmystery = 0"),
        ("panel     = 5", "panel     = 5\nmystery = 0"),
        ("name  = \"fact\"", "name  = \"fact\"\nmystery = 0"),
        ("{ when = \"all\"", "{ mystery = 0, when = \"all\""),
        ("{ to = \"object\"", "{ mystery = 0, to = \"object\""),
        (
            "{ kind = \"fact\", max = 3",
            "{ mystery = 0, kind = \"fact\", max = 3",
        ),
        ("[result]", "[result]\nmystery = 0"),
    ] {
        let error = Format::parse(&SOURCE.replacen(from, to, 1)).unwrap_err();
        assert!(matches!(error, FormatError::UnknownKey(ref key) if key == "mystery"));
        assert!(error.to_string().contains("mystery"));
    }
}

#[test]
fn deferred_keys_and_values_have_the_version_error() {
    let cases: &[(&str, &[&str])] = &[
        (
            "panel     = 5",
            &[
                "panel = 5\nnot = \"member\"",
                "panel = 5\nload = 2",
                "panel = 5\nunique = true",
            ],
        ),
        (
            "name  = \"fact\"",
            &[
                "name = \"fact\"\nsee = \"side\"",
                "name = \"fact\"\ndeal = []",
                "name = \"fact\"\nper = \"pair\"",
                "name = \"fact\"\nenough = 2",
                "name = \"fact\"\non_limit = \"stop\"",
            ],
        ),
        (
            "{ when = \"all\"",
            &[
                "{ enough = 2, when = \"all\"",
                "{ when = \"settled\"",
                "{ when = \"agreed\"",
            ],
        ),
        ("short = \"stop\"", &["short = \"tie\""]),
        (
            "while = \"new\"",
            &["while = \"objection\"", "while = \"pairs_left\""],
        ),
        (
            "{ kind = \"fact\", max = 3",
            &[
                "{ tie = true, kind = \"fact\", max = 3",
                "{ value = true, kind = \"fact\", max = 3",
                "{ picks = 3, kind = \"fact\", max = 3",
                "{ axes = [], kind = \"fact\", max = 3",
            ],
        ),
        (
            "effect = \"against\"",
            &[
                "effect = \"for\"",
                "effect = \"ask\"",
                "effect = \"replace\"",
                "effect = \"join\"",
                "effect = \"accept\"",
                "effect = \"withdraw\"",
                "effect = \"causes\"",
            ],
        ),
        (
            "form = \"score\"",
            &[
                "form = \"rank\"",
                "form = \"share\"",
                "form = \"number\"",
                "form = \"consent\"",
            ],
        ),
        (
            "count = \"points\"",
            &[
                "count = \"most\"",
                "count = \"no_objection\"",
                "count = \"median\"",
                "count = \"mean_share\"",
                "count = \"swiss\"",
                "count = \"swiss of vote\"",
            ],
        ),
        ("\"facts_not_shown\"", &["\"fact by because\""]),
    ];
    for (from, replacements) in cases {
        for to in *replacements {
            let error = Format::parse(&SOURCE.replacen(from, to, 1)).unwrap_err();
            assert!(matches!(error, FormatError::NotYet(_)), "{to}: {error}");
            assert!(
                error
                    .to_string()
                    .contains("not yet possible in this version")
            );
        }
    }
}

#[test]
fn invalid_formats_fail_before_a_talk_can_use_them() {
    for (from, to) in [
        ("\"74h\"", "\"18446744073709551615h\""),
        ("seats     = [3, 50]", "seats     = [50, 3]"),
        ("who   = \"member:12\"", "who = \"missing:12\""),
        ("same  = \"first\"", "same = \"last\""),
        ("lap = 2", "lap = 3"),
        ("range = [0, 10]", "range = [10, 0]"),
        ("\"new\"", "\"new"),
        (
            "shift = [\"first\", \"last\"]",
            "shift = [\"first\", \"object\"]",
        ),
    ] {
        assert!(
            Format::parse(&SOURCE.replacen(from, to, 1)).is_err(),
            "{to}"
        );
    }
}
