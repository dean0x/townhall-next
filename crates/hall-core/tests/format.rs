pub mod invented;

use std::time::Duration;

use hall_core::format::{Count, Form, Format, FormatError, Maximum, Need, Say, StepKind};
use invented::{LENGTH, ROUTES, SURVEY};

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
fn only_the_exact_name_of_a_built_in_format_finds_it() {
    let names = [
        "decision", "review", "devil", "forecast", "cause", "debate", "retro",
    ];
    assert!(Format::names().eq(names));
    for name in names {
        assert_eq!(Format::builtin(name).unwrap().name(), name);
    }
    for wrong in ["", "Review", "review ", "formats/review.toml", "vote"] {
        assert_eq!(
            Format::builtin(wrong),
            Err(FormatError::UnknownFormat),
            "{wrong}"
        );
    }
}

#[test]
fn an_unknown_key_names_the_key_at_each_level() {
    for (from, to) in [
        ("version = 1", "version = 1\nmystery = 0"),
        ("panel     = 5", "panel     = 5\nmystery = 0"),
        ("name  = \"facts\"", "name  = \"facts\"\nmystery = 0"),
        ("{ when = \"all\"", "{ mystery = 0, when = \"all\""),
        (
            "{ to = \"objections\"",
            "{ mystery = 0, to = \"objections\"",
        ),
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
            "name  = \"facts\"",
            &[
                "name = \"facts\"\nsee = \"side\"",
                "name = \"facts\"\nper = \"pair\"",
                "name = \"facts\"\nenough = 2",
                "name = \"facts\"\non_limit = \"stop\"",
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
            &["form = \"rank\"", "form = \"share\"", "form = \"consent\""],
        ),
        (
            "count = \"points\"",
            &[
                "count = \"most\"",
                "count = \"no_objection\"",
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
        ("seats     = [3, 500]", "seats     = [500, 3]"),
        ("who   = \"member:12\"", "who = \"missing:12\""),
        ("same  = \"first_vote\"", "same = \"last_vote\""),
        ("lap = 2", "lap = 3"),
        ("range = [0, 10]", "range = [10, 0]"),
        ("\"new\"", "\"new"),
        (
            "shift = [\"first_vote\", \"last_vote\"]",
            "shift = [\"first_vote\", \"objections\"]",
        ),
    ] {
        assert!(
            Format::parse(&SOURCE.replacen(from, to, 1)).is_err(),
            "{to}"
        );
    }
}

#[test]
fn a_format_with_one_vote_counts_each_item_and_owes_answers_in_round_1() {
    let format = Format::parse(SURVEY).unwrap();
    assert_eq!(format.result().count, Count::Each);
    assert_eq!(format.result().first, None);
    assert_eq!(format.result().counted, 2);
    assert_eq!(format.steps()[1].say[0].lap, None);
    assert_eq!(format.steps()[1].say[0].max, Maximum::Debts);
}

#[test]
fn a_kind_from_open_can_be_dealt_shown_voted_on_and_named() {
    let format = Format::parse(ROUTES).unwrap();
    assert_eq!(format.steps()[1].deal.as_deref(), Some("route"));
    assert_eq!(format.steps()[2].deal, None);
    assert_eq!(format.result().first, Some(0));
    assert_eq!(format.result().counted, 2);
    for (from, to, key) in [
        ("show  = [\"route\"]", "show = [\"rout\"]", "show"),
        ("to = \"route\"", "to = \"rout\"", "to"),
        ("deal  = \"route\"", "deal = \"rout\"", "deal"),
        ("deal  = \"route\"", "deal = \"claim\"", "deal"),
        ("deal  = \"route\"", "deal = [\"route\"]", "deal"),
        (
            "max = 1, chars",
            "because = { kind = \"route\", max = 1 }, max = 1, chars",
            "because",
        ),
    ] {
        assert!(ROUTES.contains(from), "{from}");
        assert_eq!(
            Format::parse(&ROUTES.replacen(from, to, 1)),
            Err(FormatError::Invalid(key)),
            "{to}"
        );
    }
}

#[test]
fn a_number_is_a_vote_with_no_item_and_no_range() {
    let format = Format::parse(LENGTH).unwrap();
    assert_eq!(format.result().count, Count::Median);
    assert_eq!(format.steps()[1].kind, StepKind::Vote);
    assert_eq!(format.steps()[1].say[0].form, Form::Number { reason: 100 });
    let form = "form = \"number\"";
    for (to, key) in [
        ("form = \"number\", on = \"sign\"", "on"),
        ("form = \"number\", range = [0, 9]", "range"),
        ("form = \"number\", to = \"sign\"", "to"),
        ("form = \"number\", chars = 100", "chars"),
        ("form = \"number\", max = 2", "max"),
    ] {
        assert_eq!(
            Format::parse(&LENGTH.replacen(form, to, 1)),
            Err(FormatError::Invalid(key)),
            "{to}"
        );
    }
    let in_collect = LENGTH.replacen("max = 2, chars = 200", "form = \"number\", reason = 100", 1);
    assert_eq!(Format::parse(&in_collect), Err(FormatError::Invalid("say")));
}

#[test]
fn a_result_names_one_or_two_votes_in_their_order() {
    let shift = "shift = [\"first_vote\", \"last_vote\"]";
    for to in [
        "[]",
        "[\"last_vote\", \"first_vote\"]",
        "[\"first_vote\", \"last_vote\", \"ruling\"]",
    ] {
        assert_eq!(
            Format::parse(&SOURCE.replacen(shift, &format!("shift = {to}"), 1)),
            Err(FormatError::Invalid("shift")),
            "{to}"
        );
    }
}

#[test]
fn only_the_vote_of_a_review_takes_the_items_that_are_the_same() {
    let takes: Vec<_> = Format::names()
        .flat_map(|name| {
            let format = Format::builtin(name).unwrap();
            let steps = format.steps().to_vec();
            steps.into_iter().map(move |step| (name, step))
        })
        .filter(|(_, step)| {
            let is_same = |say: &Say| matches!(say.form, Form::Score { same: true, .. });
            step.say.iter().any(is_same)
        })
        .map(|(name, step)| (name, step.name))
        .collect();
    assert_eq!(takes, [("review", "vote".to_owned())]);
    let review = include_str!("../formats/review.toml");
    for (from, to) in [
        ("same = true", "same = 1"),
        (
            "chars = 400 }]\nclose = { when = \"all\", need = 2",
            "chars = 400, same = true }]\nclose = { when = \"all\", need = 2",
        ),
    ] {
        assert!(review.contains(from), "{from}");
        assert_eq!(
            Format::parse(&review.replacen(from, to, 1)),
            Err(FormatError::Invalid("same")),
            "{to}"
        );
    }
}
