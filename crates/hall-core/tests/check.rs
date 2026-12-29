#![allow(clippy::unwrap_used)]

pub mod invented;
pub mod support;

use hall_core::check::{Numbers, OpenFault, Problem, check, open};
use hall_core::format::Format;
use hall_core::talk::{MAIN, Outcome};
use invented::{LENGTH, ROUTES, SURVEY};
use support::{Play, replay};

const DECISION: &str = include_str!("../formats/decision.toml");
const REVIEW: &str = include_str!("../formats/review.toml");

/// Each file with its name, its seats and its number of steps.
const FILES: [(&str, &str, (u16, u16), usize); 7] = [
    ("decision", DECISION, (3, 500), 6),
    ("review", REVIEW, (3, 14), 3),
    ("devil", include_str!("../formats/devil.toml"), (3, 14), 3),
    (
        "forecast",
        include_str!("../formats/forecast.toml"),
        (3, 500),
        4,
    ),
    ("cause", include_str!("../formats/cause.toml"), (3, 50), 5),
    ("debate", include_str!("../formats/debate.toml"), (4, 12), 4),
    ("retro", include_str!("../formats/retro.toml"), (3, 20), 3),
];

type Change<'a> = (&'a str, &'a str);

fn changed(source: &str, changes: &[Change<'_>]) -> Format {
    let mut source = source.to_owned();
    for (from, to) in changes {
        assert!(source.contains(from), "{from}");
        source = source.replacen(from, to, 1);
    }
    Format::parse(&source).unwrap_or_else(|err| panic!("{changes:?}: {err}"))
}

fn step(name: &str, kind: &str) -> String {
    format!(
        r#"[[step]]
name  = "{name}"
kind  = "collect"
who   = "walker"
brief = "Write one text."
say   = [{{ kind = "{kind}", max = 1, chars = 50 }}]
close = {{ when = "all", need = 1, limit = "5m", short = "stop" }}

"#
    )
}

#[test]
fn each_format_file_has_no_problem_and_takes_its_seats() {
    for (name, source, (low, high), steps) in FILES {
        let format = Format::parse(source).unwrap_or_else(|err| panic!("{name}: {err}"));
        assert_eq!(check(&format), [], "{name}");
        assert_eq!(format.name(), name);
        assert_eq!(format.steps().len(), steps, "{name}");
        // Only the positions of a debate must come from `open`.
        let options = if name == "debate" { 2 } else { 0 };
        let opens = |seats| open(&format, &numbers(seats, options));
        let refused = Err(OpenFault::Seats { low, high });
        assert_eq!(opens(low - 1), refused, "{name}");
        assert_eq!(opens(low), Ok(()), "{name}");
        assert_eq!(opens(high), Ok(()), "{name}");
        assert_eq!(opens(high + 1), refused, "{name}");
    }
}

#[test]
fn a_right_format_has_no_problem() {
    for source in [SURVEY, ROUTES, LENGTH] {
        assert_eq!(check(&Format::parse(source).unwrap()), [], "{source}");
    }
}

#[test]
fn a_broken_rule_gives_its_problem_and_no_other() {
    let decider = "[roles.decider]\nseats = [0, 1]";
    let vote = "[[step]]\nname  = \"weights\"";
    let result = "[result]";
    let claims = "[[step]]\nname  = \"claims\"";
    let same_item = step("more", "damage") + vote;
    let after_the_vote = step("end", "end") + result;
    let more_material = step("more", "more") + claims;
    let between = step("between", "sign") + vote;
    let ruling = |place: &str| {
        format!(
            r#"[[step]]
name  = "ruling"
kind  = "vote"
who   = "judge"
brief = "Choose one route."
say   = [{{ kind = "pick", form = "pick", on = "route", reason = 100 }}]
close = {{ when = "all", need = 1, limit = "5m", short = "go_on" }}

{place}"#
        )
    };
    let judge = "[roles.judge]\nseats = [0, 1]\n\n[roles.walker]";
    let early_ruling = ruling(claims);
    let last_ruling = ruling(result);
    let vote_as_item = format!(
        r#"[[step]]
name  = "guess"
kind  = "vote"
who   = "walker"
brief = "Write a number."
say   = [{{ kind = "guess", form = "number", reason = 100 }}]
close = {{ when = "all", need = 1, limit = "5m", short = "stop" }}

{vote}"#
    );
    let no_again = "again = { to = \"objections\", while = \"new\" }\n";
    let discuss = "who   = \"member:panel\"";
    let cases: &[(Problem, &str, &[Change<'_>])] = &[
        // The step shows, names or answers something that comes later.
        (
            Problem::KindTooEarly,
            DECISION,
            &[("name  = \"facts\"", "name = \"facts\"\nshow = [\"option\"]")],
        ),
        (
            Problem::KindTooEarly,
            DECISION,
            &[(
                "because = { kind = \"fact\", max = 3",
                "because = { kind = \"answer\", max = 3",
            )],
        ),
        (
            Problem::KindTooEarly,
            DECISION,
            &[(
                "effect = \"against\", to = \"option\"",
                "effect = \"against\", to = \"answer\"",
            )],
        ),
        // A closed collect step can not show its own texts.
        (
            Problem::KindTooEarly,
            SURVEY,
            &[("name  = \"walk\"", "name = \"walk\"\nshow = [\"damage\"]")],
        ),
        // The ruling is about another kind. Two steps make the item. A discussion makes it.
        (
            Problem::Items,
            DECISION,
            &[(
                "form = \"pick\", on = \"option\"",
                "form = \"pick\", on = \"fact\"",
            )],
        ),
        (Problem::Items, SURVEY, &[(vote, &same_item)]),
        (
            Problem::Items,
            SURVEY,
            &[(
                "name  = \"walk\"\nkind  = \"collect\"",
                "name = \"walk\"\nkind = \"discuss\"",
            )],
        ),
        // The first vote has another range, another kind and another form. A step follows the counted vote.
        (
            Problem::CountedVote,
            ROUTES,
            &[(
                "same  = \"before\"",
                "same = \"before\"\nsay = [{ kind = \"mark\", form = \"score\", on = \"route\", range = [0, 9], reason = 100 }]",
            )],
        ),
        (
            Problem::CountedVote,
            ROUTES,
            &[(
                "same  = \"before\"",
                "same = \"before\"\nsay = [{ kind = \"other\", form = \"score\", on = \"route\", range = [0, 5], reason = 100 }]",
            )],
        ),
        (
            Problem::CountedVote,
            ROUTES,
            &[
                (
                    "form = \"score\", on = \"route\", range = [0, 5]",
                    "form = \"number\"",
                ),
                (
                    "same  = \"before\"",
                    "same = \"before\"\nsay = [{ kind = \"mark\", form = \"score\", on = \"route\", range = [0, 5], reason = 100 }]",
                ),
            ],
        ),
        (Problem::CountedVote, SURVEY, &[(result, &after_the_vote)]),
        (
            Problem::CountedVote,
            DECISION,
            &[(
                "shift = [\"first_vote\", \"last_vote\"]",
                "shift = [\"first_vote\"]",
            )],
        ),
        (Problem::Count, SURVEY, &[("\"each\"", "\"median\"")]),
        (Problem::Count, LENGTH, &[("\"median\"", "\"each\"")]),
        // Only a count of each item by itself shows the items that are the same.
        (
            Problem::Count,
            DECISION,
            &[("reason = 300 }", "reason = 300, same = true }")],
        ),
        // Two rules in one round, no rule in a round, a rule for a round that never comes.
        (
            Problem::Rounds,
            DECISION,
            &[(
                "say   = [\n",
                "say = [\n{ lap = 1, kind = \"note\", max = 1, chars = 50 },\n",
            )],
        ),
        (
            Problem::Rounds,
            ROUTES,
            &[
                ("{ kind = \"claim\"", "{ lap = 1, kind = \"claim\""),
                (
                    "who   = \"walker\"\ndeal",
                    "again = { to = \"claims\", while = \"new\" }\nwho = \"walker\"\ndeal",
                ),
                ("laps    = 1", "laps = 2"),
            ],
        ),
        (Problem::Rounds, DECISION, &[(no_again, "")]),
        (
            Problem::Again,
            DECISION,
            &[("{ to = \"objections\"", "{ to = \"first_vote\"")],
        ),
        // A fixed number of answers, and a step between a text and its answer.
        (Problem::Answers, DECISION, &[("\"debts\"", "1")]),
        (
            Problem::Answers,
            SURVEY,
            &[(
                "[[step]]\nname  = \"replies\"",
                &(step("between", "sign") + "[[step]]\nname = \"replies\""),
            )],
        ),
        (
            Problem::NoNeed,
            DECISION,
            &[("need = 2, limit = \"10m\"", "need = 0, limit = \"10m\"")],
        ),
        (Problem::NoNeed, SURVEY, &[("need = 1", "need = 0")]),
        // The ruling comes too early, or many seats give it.
        (
            Problem::Ruling,
            ROUTES,
            &[("[roles.walker]", judge), (claims, &early_ruling)],
        ),
        (
            Problem::Ruling,
            DECISION,
            &[(decider, "[roles.decider]\nseats = [1, 1]")],
        ),
        // A role with no step, two large roles, two single seats, no large role.
        (
            Problem::Roles,
            SURVEY,
            &[(
                "[roles.warden]",
                "[roles.guest]\nseats = [0, 1]\n\n[roles.warden]",
            )],
        ),
        (
            Problem::Roles,
            SURVEY,
            &[("seats = [1, 1]", "seats = [1, 2]")],
        ),
        (
            Problem::Roles,
            SURVEY,
            &[
                (
                    "[roles.warden]",
                    "[roles.clerk]\nseats = [1, 1]\n\n[roles.warden]",
                ),
                (
                    vote,
                    &(step("between", "sign").replace("walker", "clerk") + vote),
                ),
            ],
        ),
        // Without a panel, and with a panel that is too large.
        (
            Problem::Discussion,
            DECISION,
            &[
                ("[3, 500]", "[3, 50]"),
                (discuss, "who = \"member\""),
                ("max = 2, chars = 300", "max = 1, chars = 50"),
                ("\"debts\", chars = 300", "\"debts\", chars = 50"),
            ],
        ),
        (
            Problem::Discussion,
            DECISION,
            &[
                ("all_up_to = 7", "all_up_to = 15"),
                ("max = 2, chars = 300", "max = 1, chars = 50"),
            ],
        ),
        (Problem::Material, ROUTES, &[(claims, &more_material)]),
        (Problem::Lists, DECISION, &[("\"points\"", "\"each\"")]),
        (
            Problem::Lists,
            ROUTES,
            &[("\"against\"", "\"open_objections\"")],
        ),
        (
            Problem::Lists,
            SURVEY,
            &[("\"open_objections\"", "\"facts_not_shown\"")],
        ),
        // 6 walkers with 7 texts each have 42 items.
        (Problem::TooManyItems, SURVEY, &[("max = 2", "max = 7")]),
        (
            Problem::CardTooLong,
            SURVEY,
            &[("max = 2, chars = 200", "max = 6, chars = 1100")],
        ),
        // Each of the eight lines of a text has its mark, and 78 texts are on the last card.
        (
            Problem::CardTooLong,
            REVIEW,
            &[("chars = 400", "chars = 415")],
        ),
        // The mark has more signs if a talk has 100 seats or more.
        (
            Problem::CardTooLong,
            DECISION,
            &[("max = 3, chars = 300", "max = 3, chars = 600")],
        ),
        // The seal: no card and no answer names a vote.
        (
            Problem::VoteNamed,
            DECISION,
            &[(
                "show  = [\"objection\", \"answer\", \"option\", \"fact\"]\nclose",
                "show = [\"objection\", \"score\", \"answer\", \"option\", \"fact\"]\nclose",
            )],
        ),
        (
            Problem::VoteNamed,
            DECISION,
            &[(
                "effect = \"against\", to = \"option\"",
                "effect = \"against\", to = \"score\"",
            )],
        ),
        (
            Problem::VoteNamed,
            DECISION,
            &[(
                "chars = 300, because = { kind = \"fact\"",
                "chars = 300, because = { kind = \"score\"",
            )],
        ),
        (
            Problem::VoteNamed,
            SURVEY,
            &[(vote, &vote_as_item), ("on = \"damage\"", "on = \"guess\"")],
        ),
    ];
    let wrong: Vec<_> = cases
        .iter()
        .filter_map(|(problem, source, changes)| {
            let found = check(&changed(source, changes));
            (found != [*problem]).then(|| format!("{problem:?} gave {found:?}: {changes:?}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));

    let long_facts = ("max = 3, chars = 300", "max = 3, chars = 600");
    assert_eq!(
        check(&changed(DECISION, &[long_facts, ("[3, 500]", "[3, 99]")])),
        []
    );
    // The same ruling at the end is right, and so is a step between two others.
    assert_eq!(
        check(&changed(
            ROUTES,
            &[("[roles.walker]", judge), (result, &last_ruling)]
        )),
        []
    );
    assert_eq!(check(&changed(SURVEY, &[(vote, &between)])), []);
}

#[test]
fn a_saved_talk_goes_on_and_replays_in_a_format_that_breaks_a_rule() {
    let format = changed(
        DECISION,
        &[("need = 2, limit = \"10m\"", "need = 0, limit = \"10m\"")],
    );
    assert_eq!(check(&format), [Problem::NoNeed]);
    let mut play = Play::open_in(format, 3, false, 1, &["North", "South"]);
    for n in 1..=3 {
        play.cast(n, &format!("fact\nSource {n} has a map."));
    }
    // Nobody proposes, votes or objects, and the broken rule lets the talk go on.
    for _ in 0..3 {
        play.pass_due();
        replay(&play.talk);
    }
    for n in 1..=3 {
        play.cast(n, "score A=9 B=1\nNorth is near.");
    }
    let talk = replay(&play.talk);
    assert_eq!(talk.result(MAIN).unwrap().outcome, Some(Outcome::Answered));
}

fn numbers(seats: u16, options: usize) -> Numbers {
    Numbers {
        seats,
        width: 5,
        options,
        distinct: options,
        ruling: false,
        groups: 1,
    }
}

#[test]
fn open_takes_only_numbers_that_fit_the_format() {
    let decision = Format::builtin("decision").unwrap();
    let survey = Format::parse(SURVEY).unwrap();
    let routes = Format::parse(ROUTES).unwrap();
    let length = Format::parse(LENGTH).unwrap();
    let many = changed(SURVEY, &[("max = 2", "max = 7")]);
    let needy = changed(SURVEY, &[("need = 1", "need = 3")]);
    let large = changed(DECISION, &[("[3, 500]", "[3, 5000]")]);
    let no_deal = changed(ROUTES, &[("deal  = \"route\"\n", "")]);
    let at = |seats, options| numbers(seats, options);
    let width = |width| Numbers { width, ..at(3, 0) };
    let groups = |seats, groups| Numbers {
        groups,
        ..at(seats, 0)
    };
    // A second collect step comes after the discussion.
    let collect = step("more", "more").replace("walker", "member");
    let last_vote = "[[step]]\nname  = \"last_vote\"";
    let late = changed(DECISION, &[(last_vote, &(collect + last_vote))]);
    let ruling = |seats, options| Numbers {
        ruling: true,
        ..at(seats, options)
    };
    let equal = |options, distinct| Numbers {
        distinct,
        ..at(8, options)
    };
    let seats = |low, high| Err(OpenFault::Seats { low, high });
    let cases: &[(&Format, Numbers, Result<(), OpenFault>)] = &[
        (&decision, at(2, 0), seats(3, 500)),
        (&decision, at(3, 0), Ok(())),
        (&decision, ruling(500, 12), Ok(())),
        (&decision, at(501, 0), seats(3, 500)),
        // The one warden is a seat too.
        (&survey, at(2, 0), seats(3, 7)),
        (&survey, at(3, 0), Ok(())),
        (&survey, at(7, 0), Ok(())),
        (&survey, at(8, 0), seats(3, 7)),
        (&decision, width(0), Err(OpenFault::Width)),
        (&decision, width(1), Ok(())),
        (&decision, width(50), Ok(())),
        (&decision, width(51), Err(OpenFault::Width)),
        (&decision, groups(5, 2), Err(OpenFault::Groups)),
        (&decision, groups(6, 2), Ok(())),
        (&decision, groups(8, 3), Err(OpenFault::Groups)),
        (&decision, groups(9, 3), Ok(())),
        (&decision, groups(50, 0), Err(OpenFault::Groups)),
        (&decision, groups(50, 4), Err(OpenFault::Groups)),
        // One seat discusses for all.
        (&survey, groups(7, 2), Err(OpenFault::NoGroups)),
        (&late, groups(9, 2), Err(OpenFault::NoGroups)),
        (&late, groups(9, 1), Ok(())),
        (&survey, ruling(3, 0), Err(OpenFault::NoRuling)),
        (&survey, at(3, 1), Err(OpenFault::NoOptions)),
        (&length, at(3, 1), Err(OpenFault::NoOptions)),
        (&length, at(3, 0), Ok(())),
        (&routes, at(8, 1), Err(OpenFault::FewOptions)),
        (&routes, equal(2, 1), Err(OpenFault::FewOptions)),
        (&routes, at(5, 2), Ok(())),
        (
            &routes,
            at(5, 3),
            Err(OpenFault::ManyOptions { seats: 5, most: 2 }),
        ),
        (&routes, at(8, 4), Ok(())),
        (
            &routes,
            at(8, 5),
            Err(OpenFault::ManyOptions { seats: 8, most: 4 }),
        ),
        (&no_deal, at(4, 12), Ok(())),
        (&large, at(2_000, 0), Ok(())),
        (&large, at(5_000, 0), Err(OpenFault::Rows { seats: 5_000 })),
        (
            &decision,
            equal(13, 1),
            Err(OpenFault::ManyOptions { seats: 8, most: 12 }),
        ),
        (&needy, at(3, 0), Err(OpenFault::Need { seats: 3 })),
        (&needy, at(4, 0), Ok(())),
        (&many, at(6, 0), Ok(())),
        (
            &many,
            at(7, 0),
            Err(OpenFault::Items {
                seats: 7,
                items: 42,
            }),
        ),
    ];
    let wrong: Vec<_> = cases
        .iter()
        .filter_map(|(format, numbers, expected)| {
            let found = open(format, numbers);
            (found != *expected).then(|| format!("{}: {found:?} for {numbers:?}", format.name()))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn only_a_format_with_a_panel_that_discusses_takes_groups() {
    let takes_groups = |name: &&str| {
        let two = Numbers {
            groups: 2,
            ..numbers(12, if *name == "debate" { 2 } else { 0 })
        };
        open(&Format::builtin(name).unwrap(), &two) == Ok(())
    };
    let names: Vec<_> = Format::names().filter(takes_groups).collect();
    assert_eq!(names, ["decision", "forecast", "cause"]);
}

#[test]
fn a_refusal_of_open_says_what_to_change() {
    for (fault, text) in [
        (
            OpenFault::NoGroups,
            "This format takes no groups. Run hall open again without --groups.",
        ),
        (
            OpenFault::Groups,
            "A talk has 1 to 3 groups, with at least 3 seats in each. Run hall open again with other numbers after --seats and --groups.",
        ),
        (
            OpenFault::Seats { low: 3, high: 14 },
            "This format takes 3 to 14 seats. Run hall open again with a number from 3 to 14 after --seats.",
        ),
        (
            OpenFault::ManyOptions { seats: 5, most: 2 },
            "With 5 seats, this format takes at most 2 options. Run hall open again with fewer.",
        ),
        (
            OpenFault::Rows { seats: 5_000 },
            "With 5000 seats, a step of this talk can be too long to save. Run hall open again with fewer seats.",
        ),
        (
            OpenFault::Items {
                seats: 7,
                items: 42,
            },
            "With 7 seats, a vote can have 42 texts to compare. The limit is 40. Run hall open again with fewer seats.",
        ),
    ] {
        assert_eq!(fault.to_string(), text);
    }
}

#[test]
fn the_two_lines_about_the_same_findings_count_for_the_size_of_a_card() {
    // 39 findings of 406 characters and 39 answers leave less than 200 characters free.
    let long = ("chars = 400 }]", "chars = 406 }]");
    assert_eq!(check(&changed(REVIEW, &[long, (", same = true", "")])), []);
    assert_eq!(check(&changed(REVIEW, &[long])), [Problem::CardTooLong]);
}
