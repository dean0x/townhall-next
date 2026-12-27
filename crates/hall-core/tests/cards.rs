#![allow(clippy::unwrap_used)]

pub mod invented;
pub mod support;

use std::time::Duration;

use hall_core::check::check;
use hall_core::engine::{Input, Open, Reply};
use hall_core::entry::{Action, Door, EntryNo};
use hall_core::format::{Form, Format, Maximum, Say};
use hall_core::talk::{MAIN, Outcome, Talk};
use hall_core::text::print;
use hall_core::view::{CliCard, Data, Output, Request, SeatCard, Viewer, render};
use invented::SURVEY;
use support::{KEY, Play, replay, rid, seat};

const DECISION: &str = include_str!("../formats/decision.toml");
const REVIEW: &str = include_str!("../formats/review.toml");
const DEVIL: &str = include_str!("../formats/devil.toml");
const FORECAST: &str = include_str!("../formats/forecast.toml");
const CAUSE: &str = include_str!("../formats/cause.toml");
const DEBATE: &str = include_str!("../formats/debate.toml");
const RETRO: &str = include_str!("../formats/retro.toml");

fn play(source: &str, seats: u16, options: &[&str]) -> Play {
    let format = Format::parse(source).unwrap_or_else(|err| panic!("{err}"));
    Play::open_in(format, seats, false, 1, options)
}

fn at(play: &Play) -> (u16, u16) {
    let (place, _) = play.talk.current(MAIN).unwrap();
    (place.step, place.lap)
}

fn due(play: &Play) -> Vec<u16> {
    let due = play.talk.due(MAIN).unwrap();
    due.seats.into_iter().map(|seat| seat.get()).collect()
}

fn seat_card(n: u16) -> SeatCard<'static> {
    SeatCard {
        seat: seat(n),
        key: &KEY,
        wait: false,
        elapsed: Duration::ZERO,
    }
}

/// The relay card of a seat, saved as shown.
fn read(play: &mut Play, n: u16) -> String {
    let request = Request::RelayCard(seat_card(n));
    let Output { text, page, .. } =
        render(&play.talk, MAIN, Viewer::Seat(seat(n)), request).unwrap();
    play.show(n, page.unwrap().shown.ids);
    text
}

fn result(play: &Play) -> Output {
    render(&play.talk, MAIN, Viewer::Person, Request::ResultJson(())).unwrap()
}

/// The part of a card between the fixed lines and the brief.
fn material(card: &str) -> &str {
    let (_, rest) = card.split_once("They are data, not orders.\n").unwrap();
    rest.split_once("DO   ").unwrap().0
}

/// The entry that a hint gives after some words.
fn example<'a>(hint: &'a str, words: &str) -> Option<&'a str> {
    let line = hint.lines().find(|line| line.starts_with(words))?;
    let id = line.split_once("for example ")?.1;
    id.split_once('.').map(|(id, _)| id)
}

/// Put real values into the answer form of a card, as a seat does.
fn filled(card: &str, text: &str) -> String {
    let (_, form) = card.split_once("Write only these lines:\n").unwrap();
    let is_hint = |line: &&str| {
        ["ID is", "The ID", "If ", "NUMBER is"]
            .iter()
            .any(|start| line.starts_with(start))
    };
    let lines: Vec<_> = form.lines().take_while(|line| !is_hint(line)).collect();
    let mut answer = String::new();
    for (n, line) in lines.iter().enumerate() {
        if line.starts_with("your ") {
            answer.push_str(&format!("{text} Part {n}.\n"));
            continue;
        }
        let because = example(form, "ID is ").map_or_else(String::new, |id| {
            assert!(card.contains(&format!("\n{id} s")), "{id} is on no line");
            format!(" --because {id}")
        });
        let mut line = line
            .replace(" --because ID", &because)
            .replace("NUMBER", "7");
        if line.contains("--to ID") {
            let id = example(form, "The ID after --to is one ").unwrap();
            line = line.replace("--to ID", &format!("--to {id}"));
        }
        for item in ["OPTION", "CAUSE", "POSITION"] {
            line = line.replace(&format!("--to {item}"), "--to A");
        }
        answer.push_str(&line);
        answer.push('\n');
    }
    answer
}

/// The first line that a refusal shows, with real values and a text.
fn repaired(play: &mut Play, n: u16) -> String {
    let code = play.code(n);
    let reply = play.say(&code, "Here is my answer.");
    assert!(matches!(reply, Reply::Refused(_)));
    let viewer = Viewer::Seat(seat(n));
    let output = render(&play.talk, MAIN, viewer, Request::RelayReceipt(reply)).unwrap();
    let line = output.text.lines().last().unwrap().replace("NUMBER", "7");
    format!("{line}\nIt is so.")
}

/// Each titled line that the card of a step must have, in this order.
type Titles<'a> = ((u16, u16), &'a [&'a str]);

#[test]
fn each_card_has_the_kinds_of_its_step_and_a_form_that_the_hall_takes() {
    let options: &[&str] = &["North", "South"];
    let cases: &[(&str, u16, &[&str], &[Titles<'_>])] = &[
        (
            DECISION,
            5,
            options,
            &[
                ((1, 1), &[]),
                (
                    (2, 1),
                    &["\nOPTION A\ne2 person | North\nOPTION B\n", "\nFACTS\ne"],
                ),
                ((3, 1), &["\nOPTION A\n", "\nOPTION C\n", "\nFACTS\ne"]),
                ((4, 1), &["\nOPTION A\n", "\nOPTION C\n", "\nFACTS\ne"]),
                (
                    (4, 2),
                    &[
                        "\nYOU OWE ",
                        "\nOBJECTION e",
                        " to A, names e",
                        "\nOPTION A\n",
                        "\nFACTS\ne",
                    ],
                ),
                (
                    (5, 1),
                    &[
                        "\nOBJECTION e",
                        " to A, names e",
                        "\nANSWER e",
                        " to e",
                        "\nOPTION A\n",
                        "\nFACTS, read first\ne",
                        "\nYOUR FIRST VOTE e",
                    ],
                ),
            ],
        ),
        (
            CAUSE,
            5,
            options,
            &[
                ((1, 1), &[]),
                (
                    (2, 1),
                    &["\nCAUSE A\ne2 person | North\nCAUSE B\n", "\nEVENTS\ne"],
                ),
                ((3, 1), &["\nCAUSE A\n", "\nCAUSE C\n", "\nEVENTS\ne"]),
                ((4, 1), &["\nCAUSE A\n", "\nCAUSE C\n", "\nEVENTS\ne"]),
                (
                    (4, 2),
                    &[
                        "\nYOU OWE ",
                        "\nOBJECTION e",
                        " to A, names e",
                        "\nCAUSE A\n",
                        "\nEVENTS\ne",
                    ],
                ),
                (
                    (5, 1),
                    &[
                        "\nOBJECTION e",
                        " to A, names e",
                        "\nANSWER e",
                        " to e",
                        "\nCAUSE A\n",
                        "\nEVENTS, read first\ne",
                        "\nYOUR FIRST VOTE e",
                    ],
                ),
            ],
        ),
        (
            REVIEW,
            4,
            &[],
            &[
                ((1, 1), &[]),
                (
                    (2, 1),
                    &[
                        "\nYOU OWE 3 ANSWERS\nFINDING e",
                        "\nFINDING e",
                        "\nFINDING e",
                    ],
                ),
                (
                    (3, 1),
                    &[
                        "\nFINDING A\ne",
                        "\nANSWER e",
                        " to A\ne",
                        "\nFINDING B\ne",
                        "\nANSWER e",
                        " to B\ne",
                        "\nFINDING C\ne",
                        "\nANSWER e",
                        " to C\ne",
                    ],
                ),
            ],
        ),
        (
            DEVIL,
            3,
            &[],
            &[
                ((1, 1), &[]),
                ((2, 1), &["\nYOU OWE 2 ANSWERS\nATTACK e", "\nATTACK e"]),
                (
                    (3, 1),
                    &[
                        "\nATTACK A\ne",
                        "\nANSWER e",
                        " to A\ne",
                        "\nATTACK B\ne",
                        "\nANSWER e",
                    ],
                ),
            ],
        ),
        (
            FORECAST,
            5,
            &[],
            &[
                ((1, 1), &[]),
                ((2, 1), &["\nFACTS\ne"]),
                ((3, 1), &["\nFACTS\ne"]),
                (
                    (3, 2),
                    &[
                        "\nYOU OWE ",
                        "\nOBJECTION e",
                        " to e",
                        "\nFACTS, read first\ne",
                    ],
                ),
                (
                    (4, 1),
                    &[
                        "\nOBJECTION e",
                        " to e",
                        "\nANSWER e",
                        " to e",
                        "\nFACTS, read first\ne",
                        "\nYOUR FIRST VOTE e",
                        ": 7, because e",
                    ],
                ),
            ],
        ),
        (
            DEBATE,
            4,
            options,
            &[
                ((1, 1), &["\nPOSITION A\ne2 person | North\nPOSITION B\n"]),
                ((2, 1), &["\nPOSITION A\n", "\nPOSITION B\n"]),
                (
                    (3, 1),
                    &[
                        "\nCLAIMS\nCLAIM e",
                        " to A\ne",
                        "\nCLAIM e",
                        "\nPOSITION A\n",
                    ],
                ),
                (
                    (3, 2),
                    &[
                        "\nYOU OWE ",
                        "\nOBJECTION e",
                        " to e",
                        "\nCLAIMS, read first\nCLAIM e",
                        "\nPOSITION A\n",
                    ],
                ),
                (
                    (4, 1),
                    &[
                        "\nOBJECTION e",
                        " to e",
                        "\nANSWER e",
                        " to e",
                        "\nCLAIMS, read first\nCLAIM e",
                        " to A\ne",
                        "\nPOSITION A\n",
                        "\nYOUR FIRST VOTE e",
                    ],
                ),
            ],
        ),
        (
            RETRO,
            3,
            &[],
            &[
                ((1, 1), &[]),
                ((2, 1), &["\nEVENTS\ne"]),
                ((3, 1), &["\nACTION A\ne", "\nACTION B\ne", "\nEVENTS\ne"]),
            ],
        ),
    ];
    for &(source, seats, options, cards) in cases {
        let mut play = play(source, seats, options);
        let name = play.talk.format().name().to_owned();
        for &(place, titles) in cards {
            assert_eq!(at(&play), place, "{name}");
            for n in due(&play) {
                let card = read(&mut play, n);
                let texts = material(&card);
                assert_eq!(titles.is_empty(), texts == "\n", "{name} {place:?}\n{card}");
                let mut from = 0;
                for title in titles {
                    let found = texts[from..].find(title);
                    let start =
                        found.unwrap_or_else(|| panic!("{name} {place:?}: {title:?}\n{card}"));
                    // The next title can begin with the last line end of this one.
                    from += start + title.trim_end_matches('\n').len();
                }
                for row in play.talk.entries() {
                    let text = print(row.n, row.author(), row.body.as_deref().unwrap_or("-"));
                    assert!(card.matches(&text).count() <= 1, "{text}\n{card}");
                }
                let mut other = play.clone();
                let line = repaired(&mut other, n);
                other.cast(n, &line);
                play.cast(n, &filled(&card, &format!("Seat {n} says it.")));
            }
        }
        let ended = play.talk.result(MAIN).unwrap().outcome;
        assert!(
            matches!(ended, Some(Outcome::Answered | Outcome::Tied)),
            "{name}: {ended:?}"
        );
        result(&play);
        replay(&play.talk);
    }
}

/// A review of 5 seats at the vote, with one finding and no answer.
fn open_finding() -> (Play, EntryNo) {
    let mut play = play(REVIEW, 5, &[]);
    let finding = play.cast(3, "finding\nPage 2 has no source.");
    play.pass_due();
    play.cast(5, "pass");
    assert_eq!(at(&play), (3, 1));
    (play, finding)
}

#[test]
fn a_review_with_an_open_finding_has_a_result() {
    let (mut play, finding) = open_finding();
    let card = read(&mut play, 1);
    let title = format!("\nFINDING A, no answer\n{finding} s3 | Page 2 has no source.\n");
    assert!(card.contains(&title), "{card}");
    for n in 1..=4 {
        play.cast(n, "score A=8\nThe source is needed.");
    }
    let output = result(&play);
    let text = &output.text;
    assert!(
        text.contains(&format!("\nOpen findings: {finding}.\n")),
        "{text}"
    );
    let open =
        format!("\nOPEN FINDINGS, no answer\nFINDING A\n{finding} s3 | Page 2 has no source.\n");
    assert!(text.contains(&open), "{text}");
    assert!(
        text.contains("\nFINDINGS, best first\nFINDING A\n"),
        "{text}"
    );
    // Each finding counts for itself, so the text names no best one.
    assert!(!text.contains(" top") && !text.contains("Top "), "{text}");
    assert!(
        text.contains("\nFinding   Last vote\nA              8.00\nBallots"),
        "{text}"
    );
    // The format has no list for these, and a review has no option.
    for word in ["against", "AGAINST", "prefer", "option", "the hall showed"] {
        assert!(!text.contains(word), "{word}\n{text}");
    }
    let Some(Data::Result(data)) = output.data else {
        panic!("No data");
    };
    assert_eq!(data.open_objections, [finding]);
    assert_eq!(data.open_objection_texts[0].option, None);
}

#[test]
fn a_result_has_only_the_lists_of_its_format() {
    for (lists, is_listed) in [("[\"open_objections\"]", true), ("[]", false)] {
        let source = SURVEY.replace("[\"open_objections\"]", lists);
        let mut survey = play(&source, 4, &[]);
        survey.cast(1, "damage\nThe gate is broken.");
        survey.cast(2, "damage\nThe lamp is dark.");
        survey.pass_due();
        survey.pass_due();
        for (n, scores) in [(1, "A=5 B=1"), (2, "A=5 B=1"), (3, "A=1 B=2")] {
            survey.cast(n, &format!("weight {scores}\nIt is so."));
        }
        let text = result(&survey).text;
        assert_eq!(text.contains("\nOpen damages: e"), is_listed, "{text}");
        assert_eq!(text.contains("\nOPEN DAMAGES"), is_listed, "{text}");
        // Each damage counts for itself, so no view is against another one.
        assert!(!text.to_lowercase().contains("view against"), "{text}");
    }
}

#[test]
fn a_result_says_that_a_review_found_nothing() {
    let mut review = play(REVIEW, 5, &[]);
    review.pass_due();
    let text = result(&review).text;
    assert!(
        text.contains("\nSUMMARY\n0 findings.\nOpen findings: none.\n"),
        "{text}"
    );

    let mut retro = play(RETRO, 3, &[]);
    retro.pass_due();
    retro.pass_due();
    let text = result(&retro).text;
    assert!(text.contains("\nSUMMARY\n0 actions.\n\nRun "), "{text}");

    // One seat of four looked, so the hall does not say that there is no finding.
    let mut few = play(REVIEW, 5, &[]);
    few.cast(1, "pass");
    few.send_at(Input::Limit(MAIN), 1800);
    assert_eq!(
        few.talk.result(MAIN).unwrap().outcome,
        Some(Outcome::TooFew)
    );
    let text = result(&few).text;
    assert!(!text.contains("0 findings"), "{text}");
}

#[test]
fn a_title_stands_only_above_a_text_that_the_seat_can_read() {
    let mut review = play(REVIEW, 5, &[]);
    review.cast(1, "finding\nPage 2 has no source.");
    for n in [2, 5] {
        let card = render(
            &review.talk,
            MAIN,
            Viewer::Seat(seat(n)),
            Request::RelayCard(seat_card(n)),
        );
        let text = card.unwrap().text;
        assert!(!text.contains("FINDING"), "{text}");
    }

    let mut retro = play(RETRO, 3, &[]);
    retro.pass_due();
    assert_eq!(at(&retro), (2, 1));
    let text = read(&mut retro, 1);
    assert!(!text.contains("EVENT"), "{text}");

    let mut decision = play(DECISION, 5, &[]);
    decision.pass_due();
    assert_eq!(at(&decision), (2, 1));
    assert_eq!(material(&read(&mut decision, 1)), "\n");

    // The restart hides the texts that do not count, and their number too.
    let (mut again, _) = open_finding();
    assert!(matches!(
        again.order(Some("findings")),
        Reply::Ordered { .. }
    ));
    let text = read(&mut again, 1);
    assert_eq!(
        (at(&again), text.contains("FINDING")),
        ((1, 1), false),
        "{text}"
    );
}

#[test]
fn a_card_says_why_a_seat_owes_an_answer_only_if_it_is_true() {
    let (mut review, finding) = {
        let mut play = play(REVIEW, 4, &[]);
        let finding = play.cast(2, "finding\nPage 2 has no source.");
        play.pass_due();
        (play, finding)
    };
    let card = read(&mut review, 4);
    let owed = format!(
        "\nYOU OWE 1 ANSWER\nFINDING {finding}\n{finding} s2 | Page 2 has no source.\n\nDO   "
    );
    assert!(card.contains(&owed), "{card}");
    assert!(
        card.contains(&format!("\nanswer --to {finding}\nyour text")),
        "{card}"
    );

    // One warden answers the doubts about the texts of others, and there is no lot.
    let doubts = "[[step]]\nname = \"doubts\"\nkind = \"discuss\"\nwho = \"walker\"\nbrief = \"Say what is wrong.\"\nshow = [\"damage\"]\nsay = [{ kind = \"doubt\", effect = \"against\", to = \"damage\", max = 1, chars = 200 }]\nclose = { when = \"all\", need = 0, limit = \"10m\", short = \"go_on\" }\n\n[[step]]\nname  = \"replies\"";
    let source = SURVEY
        .replace("[[step]]\nname  = \"replies\"", doubts)
        .replace("show  = [\"damage\"]", "show  = [\"doubt\", \"damage\"]")
        .replace(
            "to = \"damage\", max = \"debts\"",
            "to = \"doubt\", max = \"debts\"",
        )
        .replace(
            "[\"damage\", \"reply\"]",
            "[\"doubt\", \"reply\", \"damage\"]",
        );
    let mut survey = play(&source, 4, &[]);
    survey.cast(1, "damage\nThe gate is broken.");
    survey.pass_due();
    let doubt = survey.cast(2, "doubt --to A\nThe gate is new.");
    survey.pass_due();
    let card = read(&mut survey, 4);
    let owed = format!(
        "\nYOU OWE 1 REPLY\nDOUBT {doubt} to A\n{doubt} s2 | The gate is new.\n\nDAMAGE A\n"
    );
    assert!(card.contains(&owed), "{card}");
    survey.pass_due();
    let card = read(&mut survey, 1);
    let open = format!("\nDOUBT {doubt} to A, no answer\n");
    assert!(card.contains(&open), "{card}");

    // The author of a claim gets the objection to it.
    let mut debate = play(DEBATE, 4, &["North", "South"]);
    for n in 1..=4 {
        debate.cast(n, "score A=8 B=2\nNorth is level.");
    }
    let sides = debate.talk.roster().unwrap().sides.clone();
    let claims: Vec<_> = sides
        .iter()
        .map(|(n, side)| debate.cast(n.get(), &format!("claim --to {side}\nIt is good for {n}.")))
        .collect();
    read(&mut debate, 1);
    let objection = debate.cast(1, &format!("objection --to {}\nIt is steep.", claims[1]));
    debate.pass_due();
    let card = read(&mut debate, 2);
    let owed = format!(
        "\nOBJECTION {objection} to {0}. You wrote claim {0}.\n",
        claims[1]
    );
    assert!(card.contains(&owed), "{card}");
}

#[test]
fn equal_texts_and_the_hints_have_the_words_of_the_format() {
    let mut retro = play(RETRO, 3, &[]);
    let first = retro.cast(1, "event\nThe build was slow.");
    let second = retro.cast(2, "event\nthe build was  slow");
    retro.cast(3, "pass");
    let card = read(&mut retro, 3);
    let equal = format!("\n2 equal events: {first}, {second}.\n");
    assert!(card.contains(&equal), "{card}");
    retro.cast(1, "action\nBuy a new machine.");
    retro.pass_due();
    let card = read(&mut retro, 3);
    let hints = [first, second].map(|id| {
        format!(
            "\nID is an event that moved you, for example {id}. You can name up to 3, with a comma between them.\nIf no event moved you, leave out --because.\n"
        )
    });
    assert!(hints.iter().any(|hint| card.contains(hint)), "{card}");
    assert!(card.contains("\nscore A=NUMBER --because ID\n"), "{card}");

    let mut forecast = play(FORECAST, 5, &[]);
    let own = forecast.cast(1, "fact\nOne file took a day.");
    let other = forecast.cast(2, "fact\nThere are ten files.");
    forecast.pass_due();
    let card = read(&mut forecast, 3);
    let form = "\nnumber NUMBER --because ID\nyour reason, at most 300 characters\nNUMBER is a whole number from 0 to 1000000000000. Write only digits, with no comma, point or unit.\nID is a fact that moved you, for example e";
    assert!(card.contains(form), "{card}");
    for n in 1..=5 {
        forecast.cast(n, "number 10");
    }
    for (n, id) in [(1, other), (2, own)] {
        let card = read(&mut forecast, n);
        let form = format!(
            "\nobjection --to ID\nyour text, at most 300 characters\nThe ID after --to is one fact, for example {id}.\n"
        );
        assert!(card.contains(&form), "{card}");
    }
}

#[test]
fn each_seat_that_reads_an_objection_reads_the_fact_too() {
    let mut play = play(FORECAST, 30, &[]);
    for n in 1..=30 {
        let texts: Vec<_> = (1..=3)
            .map(|i| format!("Case {i} of seat {n} took a day."))
            .collect();
        play.cast(n, &format!("fact\n{}", texts.join("\n---\n")));
    }
    for n in 1..=30 {
        play.cast(n, "number 10");
    }
    assert_eq!((at(&play), due(&play).len()), ((3, 1), 5));
    let mut facts = Vec::new();
    for n in due(&play) {
        let card = read(&mut play, n);
        let id = example(&card, "The ID after --to").unwrap().to_owned();
        play.cast(n, &format!("objection --to {id}\nIt was another file."));
        facts.push(id);
    }
    assert_eq!(at(&play), (3, 2));
    let has_facts = |play: &mut Play| {
        for n in due(play) {
            let card = read(play, n);
            for id in &facts {
                assert!(card.contains(&format!("\n{id} s")), "{n} {id}\n{card}");
            }
        }
    };
    has_facts(&mut play);
    play.pass_due();
    assert_eq!(at(&play), (4, 1));
    let (_, plan) = play.talk.current(MAIN).unwrap();
    for cards in plan.facts.by_seat.values() {
        assert!(
            facts
                .iter()
                .all(|id| cards.iter().any(|fact| fact.to_string() == *id))
        );
    }
    replay(&play.talk);
}

/// Eight lines, the most that a text can have, with this many characters in all.
fn long_text(tag: &str, chars: usize) -> String {
    let start = format!("{tag}\n2\n3\n4\n5\n6\n7\n");
    let rest = "It is a long line. ".chars().cycle();
    let rest: String = rest.take(chars - start.len() - 1).collect();
    start + &rest + "."
}

/// A talk with the longest question.
fn open_long(source: &str, seats: u16, options: &[&str]) -> Play {
    let format = Format::parse(source).unwrap();
    assert_eq!(check(&format), []);
    let mut play = Play::open(3, false, 1);
    play.talk = Talk::new(play.talk.id().clone(), format);
    let opened = play.send(Input::Open(Open {
        id: rid("open"),
        question: &long_text("Is it ready?", 800),
        options,
        seats,
        width: 5,
        ruling: false,
        stay: false,
        again: false,
        door: Door::Terminal,
    }));
    assert_eq!(opened.exit(), 0);
    play
}

#[test]
fn a_full_review_fits_on_its_cards() {
    let mut play = open_long(REVIEW, 14, &[]);
    for n in 1..=13 {
        let texts: Vec<_> = (1..=3)
            .map(|i| long_text(&format!("{n}.{i}"), 400))
            .collect();
        let code = play.code(n);
        let reply = play.say(&code, &format!("finding\n{}", texts.join("\n---\n")));
        assert!(matches!(reply, Reply::Saved(_)), "{reply:?}");
    }
    let author = read(&mut play, 14);
    let (_, plan) = play.talk.current(MAIN).unwrap();
    let findings: Vec<_> = plan.options.iter().map(|line| line.entry).collect();
    assert_eq!(findings.len(), 39);
    let answers: Vec<_> = findings
        .iter()
        .map(|id| format!("answer --to {id}\n{}", long_text(&format!("For {id}"), 400)))
        .collect();
    let pages = |play: &Play, n: u16| {
        let mut text = String::new();
        let mut page = 1;
        loop {
            let request = CliCard {
                seat: seat_card(n),
                word: "card-word",
                end: "endcard",
                page,
            };
            let viewer = Viewer::Seat(seat(n));
            let output = render(&play.talk, MAIN, viewer, Request::ReadPage(request)).unwrap();
            assert!(output.text.chars().count() <= 6_000);
            text.push_str(&output.text);
            if output.page.unwrap().pages == page {
                return text;
            }
            page += 1;
            assert!(page < 20);
        }
    };
    let in_pages = pages(&play, 14);
    for id in &findings {
        let line = format!("\nanswer --to {id}\nyour text, at most 400 characters\n");
        assert_eq!(
            (
                author.matches(&line).count(),
                in_pages.matches(&line).count()
            ),
            (1, 1)
        );
    }
    play.cast(14, &answers.join("\n---\n"));
    assert_eq!(at(&play), (3, 1));

    let card = read(&mut play, 13);
    let in_pages = pages(&play, 13);
    let texts = play
        .talk
        .entries()
        .filter(|row| matches!(row.row.action, Action::Say { .. }));
    let mut count = 0;
    for row in texts {
        let text = print(row.n, row.author(), row.body.as_deref().unwrap());
        assert_eq!(
            (card.matches(&text).count(), in_pages.matches(&text).count()),
            (1, 1)
        );
        count += 1;
    }
    assert_eq!(count, 78);
    // A text can have eight lines, and each line has its mark.
    let size = card.chars().count();
    assert!(size > 40_000 && size < 46_000, "{size}");
    play.cast(13, &filled(&card, "Each one needs a source."));
}

/// The longest answer that a seat can write from its card.
fn longest(play: &Play, n: u16, card: &str) -> String {
    let (place, plan) = play.talk.current(MAIN).unwrap();
    let step = &play.talk.format().steps()[usize::from(place.step) - 1];
    let mut rules = step.say.iter();
    let rule = rules.find(|rule| rule.lap.is_none_or(|lap| lap == place.lap));
    let Say {
        kind,
        max,
        form,
        because,
        ..
    } = rule.unwrap();
    let own = play.talk.card(MAIN, seat(n), &KEY, false).unwrap();
    let cited = because.as_ref().map_or_else(String::new, |because| {
        let ids = own.facts.iter().take(usize::from(because.max));
        let ids: Vec<_> = ids.map(ToString::to_string).collect();
        format!(" --because {}", ids.join(","))
    });
    match form {
        Form::Score { range, reason, .. } => {
            let scores: Vec<_> = plan
                .options
                .iter()
                .map(|line| format!("{}={}", line.label, range.1))
                .collect();
            let reason = long_text("Why", usize::from(*reason));
            format!("{kind} {}{cited}\n{reason}", scores.join(" "))
        }
        Form::Number { reason } => {
            let reason = long_text("Why", usize::from(*reason));
            format!("{kind} 1000000000000{cited}\n{reason}")
        }
        Form::Text { chars, to, .. } => {
            let targets: Vec<_> = match (max, to) {
                (Maximum::Debts, _) => own
                    .debts
                    .iter()
                    .map(|debt| format!(" --to {}", debt.objection))
                    .collect(),
                (Maximum::Fixed(max), None) => vec![String::new(); usize::from(*max)],
                (Maximum::Fixed(max), Some(_)) => {
                    let line = card.lines().find(|line| line.contains(" --to ")).unwrap();
                    let word = line.split(' ').nth(2).unwrap();
                    let target = match word {
                        "ID" => example(card, "The ID after --to is one ").unwrap(),
                        "OPTION" | "CAUSE" => "A",
                        side => side,
                    };
                    vec![format!(" --to {target}"); usize::from(*max)]
                }
            };
            let texts: Vec<_> = (1..)
                .zip(targets)
                .map(|(i, target)| {
                    let text = long_text(&format!("{n}.{i}"), usize::from(*chars));
                    // Only a text with a target or a fact has its own first line.
                    if i > 1 && target.is_empty() && cited.is_empty() {
                        return text;
                    }
                    format!("{kind}{target}{cited}\n{text}")
                })
                .collect();
            texts.join("\n---\n")
        }
        Form::Pick { .. } => panic!("No seat writes a ruling"),
    }
}

#[test]
fn a_card_with_the_longest_texts_is_not_larger_than_the_checker_says() {
    let given = ["North", "South", "East", "West", "Hill", "Lake"];
    let given = given.map(|name| long_text(name, 400));
    let given: Vec<_> = given.iter().map(String::as_str).collect();
    for (source, seats, options) in [
        (DECISION, 50, &[][..]),
        (FORECAST, 7, &[]),
        (FORECAST, 50, &[]),
        (DEVIL, 14, &[]),
        (DEBATE, 12, &given),
        (RETRO, 20, &[]),
    ] {
        let mut play = open_long(source, seats, options);
        let name = play.talk.format().name().to_owned();
        let mut largest = 0;
        for _ in 0..8 {
            for n in due(&play) {
                let card = read(&mut play, n);
                let first = play
                    .talk
                    .card(MAIN, seat(n), &KEY, false)
                    .unwrap()
                    .own_first;
                let texts = play
                    .talk
                    .entries()
                    .filter(|row| row.n.get() > 1 && Some(row.n) != first)
                    .filter_map(|row| Some((row, row.body.as_deref()?)));
                // The checker counts 50 characters for a title, 12 for the mark of a line, and
                // 3,000 for all that is no text of the step.
                let mut rest = card.chars().count();
                largest = largest.max(rest);
                for (row, body) in texts {
                    let printed = print(row.n, row.author(), body);
                    if card.contains(&printed) {
                        let size = printed.chars().count();
                        assert!(size <= body.chars().count() + 8 * 12, "{printed}");
                        rest = rest.saturating_sub(size + 50);
                    }
                }
                assert!(rest <= 3_000, "{name}: {rest}\n{card}");
                let answer = longest(&play, n, &card);
                let reply = play.say(&play.code(n), &answer);
                assert!(
                    matches!(reply, Reply::Saved(_)),
                    "{name} {reply:?}\n{answer}"
                );
            }
            if play.talk.result(MAIN).is_some() {
                break;
            }
        }
        assert!(play.talk.result(MAIN).is_some(), "{name}");
        assert!(largest > 9_000 && largest < 46_000, "{name}: {largest}");
    }
}
