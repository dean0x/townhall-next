//! What an agent reads after a wrong answer: the wrong part, and one right first line.
#![allow(clippy::unwrap_used)]

pub mod support;

use std::time::Duration;

use hall_core::engine::{Input, Refusal, Reply, Say};
use hall_core::entry::{Action, Door, EntryNo};
use hall_core::format::Format;
use hall_core::talk::{Act, MAIN, Payload};
use hall_core::text::{Answer, AnswerError, AnswerInput, Fault, OptionId};
use hall_core::view::{Receipt, Request, SeatCard, Viewer, render};
use support::{KEY, Play, seat};

const FACT: &str = "\nUse this first line, and write your text on the next line:\nfact";
const OPTION: &str = "\nUse this first line, and write your text on the next line:\noption";
const OBJECTION: &str =
    "\nUse this first line, and write your text on the next line:\nobjection --to A";
const SCORE: &str =
    "\nEach NUMBER is a whole number from 0 to 10. Use this first line:\nscore A=NUMBER B=NUMBER";

const WORD: &str = "The answer does not start with the right word. Write nothing before it.";
const PASS: &str = "A pass has no other text. To pass, write only: pass";
const SAME_LINE: &str = "Other text is on the first line. Write your text on the next line.";
const FLAG: &str = "A flag is not valid, or it comes two times.";
const TO: &str = "The part --to is missing or not valid.";
const BECAUSE: &str = "The part --because is not valid. Leave it out, or give only ids that your card permits there, with a comma between them.";
const NUMBERS: &str = "The numbers are not valid. Give each letter on your card one number.";
const SEPARATOR: &str = "A line --- is not valid here.";
const NO_TEXT: &str = "There is no text.";
const HEAD: &str = "Each text after a line --- needs its own first line.";
const TEMPLATE: &str = "Replace the template words. Send the answer again.";

const NUMBER: &str =
    "\nNUMBER is a whole number from 0 to 1000000000000. Use this first line:\nnumber NUMBER";
const DIGITS: &str = "The number is not valid. Write one whole number with only digits, with no comma, point or unit.";

fn relay(play: &mut Play, n: u16, answer: &str) -> String {
    let before = play.talk.entries().count();
    let reply = play.say(&play.code(n), answer);
    assert!(
        matches!(reply, Reply::Refused(Refusal::Answer(_))),
        "{answer}: {reply:?}"
    );
    assert_eq!(play.talk.entries().count(), before, "{answer}");
    let request = Request::RelayReceipt(reply);
    let out = render(&play.talk, MAIN, Viewer::Seat(seat(n)), request).unwrap();
    assert_eq!(out.exit, 2);
    assert!(out.text.lines().count() <= 4, "{}", out.text);
    out.text
}

fn check(play: &mut Play, example: &str, cases: &[(&str, &str)]) {
    for (answer, cause) in cases {
        let text = relay(play, 1, answer);
        assert_eq!(text, format!("{cause}{example}"), "{answer}");
    }
}

fn at_option() -> Play {
    let mut play = Play::open(3, false, 1);
    play.pass_due();
    play
}

fn at_vote() -> Play {
    let mut play = at_option();
    play.pass_due();
    play
}

fn at_objections() -> Play {
    let mut play = at_vote();
    for n in 1..=3 {
        play.cast(n, "score A=8 B=3");
    }
    play
}

#[test]
fn a_refused_text_names_its_wrong_part() {
    let mut play = Play::open(3, false, 1);
    let four = "fact\nOne.\n---\nTwo.\n---\nThree.\n---\nFour.";
    check(
        &mut play,
        FACT,
        &[
            ("", WORD),
            ("\nfact\nThe road is dry.", WORD),
            ("Here is my fact.\nfact\nThe road is dry.", WORD),
            ("we know this:\nfact\nThe road is dry.", WORD),
            ("fact: the road is dry.", WORD),
            ("option\nTake the road.", WORD),
            ("pass\nI know nothing.", PASS),
            ("fact Dry", SAME_LINE),
            ("fact A=3\nThe road is dry.", SAME_LINE),
            ("fact --about A\nThe road is dry.", FLAG),
            ("fact --to\nThe road is dry.", TO),
            ("fact --to A\nThe road is dry.", TO),
            ("fact --because\nThe road is dry.", BECAUSE),
            ("fact --because e1\nThe road is dry.", BECAUSE),
            ("fact\nThe road is dry.\n---\n", SEPARATOR),
            ("fact", NO_TEXT),
            ("fact\n \n", NO_TEXT),
            (
                four,
                "There are too many texts. A line --- starts a new text. Send at most 3.",
            ),
            ("fact\nyour text, at most 300 characters", TEMPLATE),
        ],
    );
}

#[test]
fn the_likely_errors_in_the_option_step_get_a_line_to_copy() {
    let mut play = at_option();
    check(
        &mut play,
        OPTION,
        &[
            ("pass My way is in the list.", PASS),
            ("Pass. My way is in the list.", PASS),
            ("I propose this option:\noption\nUse a list.", WORD),
            ("option List", SAME_LINE),
            (
                "option\nUse a list.\n---\nUse a map.",
                "There are too many texts. A line --- starts a new text. Send at most 1.",
            ),
        ],
    );
}

#[test]
fn a_refused_vote_names_its_wrong_part() {
    let mut play = at_vote();
    check(
        &mut play,
        SCORE,
        &[
            ("score\nNorth is level.", NUMBERS),
            ("score A=8\nNorth is level.", NUMBERS),
            ("score A=8 B=11\nNorth is level.", NUMBERS),
            ("score A=8 B=-1\nNorth is level.", NUMBERS),
            ("score A=8 B=3 C=2\nNorth is level.", NUMBERS),
            ("score A=8 A=3\nNorth is level.", NUMBERS),
            ("score A=high B=low\nNorth is level.", NUMBERS),
            ("score A", NUMBERS),
            ("score A=8 B=3 North is level.", SAME_LINE),
            ("score A=8 B=3 --to A\nNorth is level.", TO),
            ("score A=8 B=3 --because e99\nNorth is level.", BECAUSE),
            ("score A=8 B=3 --because e4,\nNorth is level.", BECAUSE),
            ("score A=8 B=3 --because e4, North\nIt is level.", BECAUSE),
            ("score A=8 B=3 --because e4 e5\nNorth is level.", SAME_LINE),
            (
                "score A=8 B=3 --because e4,e5,e6,e7\nNorth is level.",
                "The part --because has too many ids. Name at most 3.",
            ),
            ("score A=8 B=3\nNorth is level.\n---\nIt is dry.", SEPARATOR),
            ("score A=NUMBER B=NUMBER\nNorth is level.", TEMPLATE),
            ("pass North is level.", PASS),
        ],
    );
}

#[test]
fn a_refused_objection_names_its_wrong_part() {
    let mut play = at_objections();
    check(
        &mut play,
        OBJECTION,
        &[
            ("objection\nThe slope is steep.", TO),
            ("objection --to OPTION\nThe slope is steep.", TO),
            ("objection --to C\nThe slope is steep.", TO),
            ("objection --to e1\nThe slope is steep.", TO),
            ("objection --to A --to B\nThe slope is steep.", FLAG),
            ("objection --to A The slope is steep.", SAME_LINE),
            ("objection --to A\nIt is steep.\n---\nIt is wet.", HEAD),
            (
                "objection --to A\nIt is steep.\n---\nobjection --to B It is wet.",
                SAME_LINE,
            ),
            ("objection --to A\nIt is steep.\n---\nobjection\nWet.", TO),
        ],
    );
}

/// The line comes back alone, then with the text that a seat adds.
fn repair(play: &mut Play, n: u16, wrong: &str, text: &str) -> String {
    let refusal = relay(play, n, wrong);
    let line = refusal.lines().last().unwrap().to_owned();
    relay(play, n, &line);
    play.cast(n, &format!("{}\n{text}", line.replace("NUMBER", "7")));
    line
}

#[test]
fn the_line_of_a_refusal_is_saved_with_a_text_for_each_form() {
    let mut play = Play::open(3, false, 1);
    assert_eq!(repair(&mut play, 1, "Hello.", "The road is dry."), "fact");
    play.pass_due();
    assert_eq!(repair(&mut play, 1, "Hello.", "Use a list."), "option");
    play.pass_due();
    let line = repair(&mut play, 1, "Hello.", "North is level.");
    assert_eq!(line, "score A=NUMBER B=NUMBER C=NUMBER");
    for n in 2..=3 {
        play.cast(n, "score A=8 B=3 C=1");
    }
    let line = repair(&mut play, 1, "Hello.", "The slope is steep.");
    assert_eq!(line, "objection --to A");
    play.pass_due();
    let due = play.talk.due(MAIN).unwrap();
    assert_eq!((due.place.step, due.place.lap), (4, 2));
    let debtor = due.seats[0].get();
    let debt = play
        .talk
        .card(MAIN, seat(debtor), &KEY, false)
        .unwrap()
        .debts[0]
        .objection;
    let line = repair(&mut play, debtor, "Hello.", "It is short.");
    assert_eq!(line, format!("answer --to {debt}"));
}

fn receipt(play: &mut Play, head: &[&str], body: &str, viewer: Viewer) -> String {
    let reply = play.send(Input::Say(Say {
        code: &play.code(1),
        answer: AnswerInput::Cli { head, body },
        door: Door::Terminal,
    }));
    let request = Request::Receipt(Receipt {
        reply,
        word: Some("t9m1-s1-word"),
        submitted_pass: false,
    });
    render(&play.talk, MAIN, viewer, request).unwrap().text
}

#[test]
fn the_command_line_says_where_the_right_line_goes() {
    let viewer = Viewer::Seat(seat(1));
    let mut play = at_objections();
    assert_eq!(
        receipt(&mut play, &["objection", "The", "slope"], "", viewer),
        format!(
            "{SAME_LINE}\nWrite this after the act code, and put your text on standard input:\nobjection --to A\nRun hall next t9m1-s1-word.\n"
        )
    );
    let mut play = at_vote();
    assert_eq!(
        receipt(&mut play, &["score", "A=8"], "North.", viewer),
        format!(
            "{NUMBERS}\nEach NUMBER is a whole number from 0 to 10. Write this after the act code:\nscore A=NUMBER B=NUMBER\nRun hall next t9m1-s1-word.\n"
        )
    );
    // A person has no seat, so no line of a seat fits.
    assert_eq!(
        receipt(&mut play, &["score", "A=8"], "North.", Viewer::Person),
        format!("{NUMBERS}\nRun hall next t9m1-s1-word.\n")
    );
}

#[test]
fn a_refusal_without_a_wrong_form_has_no_line_to_copy() {
    let mut play = at_vote();
    let long = format!("score A=8 B=3\n{}", "n".repeat(301));
    assert_eq!(
        relay(&mut play, 1, &long),
        "This text counts as 301 characters. The limit is 300. Shorten it and send it again."
    );
    let reply = play.say("t9m1-s1-x", "pass");
    let out = render(
        &play.talk,
        MAIN,
        Viewer::Person,
        Request::RelayReceipt(reply),
    );
    assert_eq!(out.unwrap().text, "Not saved. Get a new card.");
}

#[test]
fn a_card_and_its_refusal_show_the_same_first_words() {
    let mut play = at_vote();
    let request = Request::RelayCard(SeatCard {
        seat: seat(1),
        key: &KEY,
        wait: false,
        elapsed: Duration::ZERO,
    });
    let card = render(&play.talk, MAIN, Viewer::Seat(seat(1)), request).unwrap();
    let refusal = relay(&mut play, 1, "score");
    assert!(card.text.contains(refusal.lines().last().unwrap()));
}

#[test]
fn a_seat_outside_the_step_gets_no_line_of_it() {
    let mut play = Play::open(8, false, 1);
    play.pass_due();
    play.pass_due();
    for n in 1..=8 {
        play.cast(n, "score A=8 B=3");
    }
    let due = play.talk.due(MAIN).unwrap();
    assert_eq!((due.place.step, due.seats.len()), (4, 5));
    let wrong = Reply::Refused(Refusal::Answer(AnswerError::Form(Fault::Word)));
    for n in 1..=8 {
        let viewer = Viewer::Seat(seat(n));
        let out = render(&play.talk, MAIN, viewer, Request::RelayReceipt(wrong)).unwrap();
        let example = if due.seats.contains(&seat(n)) {
            OBJECTION
        } else {
            ""
        };
        assert_eq!(out.text, format!("{WORD}{example}"), "s{n}");
    }
}

fn read(answer: &str) -> Result<Answer<'_>, AnswerError> {
    AnswerInput::Relay(answer).check()?.parse()
}

#[test]
fn a_number_has_only_digits_and_the_hall_does_not_guess() {
    for (answer, expected) in [
        ("number 0\nNothing is left.", 0),
        ("number 14\nIt is near.", 14),
        ("number 1000000000000\nIt is far.", 1_000_000_000_000),
    ] {
        let Ok(Answer::Number { kind, value, .. }) = read(answer) else {
            panic!("{answer}: {:?}", read(answer))
        };
        assert_eq!((kind, value), ("number", expected));
    }
    let Ok(Answer::Number { because, .. }) = read("number 14 --because e4, e5") else {
        panic!("A number needs no reason")
    };
    assert_eq!(because.len(), 2);
    for (words, fault) in [
        ("1,450", Fault::Number),
        ("1.450", Fault::Number),
        ("1_450", Fault::Number),
        ("1 450", Fault::Number),
        ("1.5", Fault::Number),
        ("12%", Fault::Number),
        ("12d", Fault::Number),
        ("+3", Fault::Number),
        ("-3", Fault::Number),
        ("~14", Fault::Number),
        ("1e3", Fault::Number),
        ("10-14", Fault::Number),
        ("\u{0661}\u{0664}", Fault::Number),
        ("many days", Fault::Number),
        ("1000000000001", Fault::Number),
        ("99999999999999999999999999", Fault::Number),
        ("14 days", Fault::SameLine),
        ("14 --to e4", Fault::To),
    ] {
        let answer = format!("number {words}\nIt is near.");
        assert_eq!(read(&answer), Err(AnswerError::Form(fault)), "{words}");
    }
    assert_eq!(
        read("number NUMBER\nIt is near."),
        Err(AnswerError::Template)
    );
}

/// A forecast of 3 seats at its first vote, with one fact.
fn at_number() -> (Play, EntryNo) {
    let format = Format::parse(include_str!("../formats/forecast.toml")).unwrap();
    let mut play = Play::open_in(format, 3, false, 1, &[]);
    let fact = play.cast(1, "fact\nOne file took a day.");
    play.pass_due();
    (play, fact)
}

#[test]
fn a_refused_number_gets_one_line_to_copy() {
    let (mut play, fact) = at_number();
    check(
        &mut play,
        NUMBER,
        &[
            ("number 1,450\nIt is far.", DIGITS),
            ("number 1.5\nIt is far.", DIGITS),
            ("number 12%\nIt is far.", DIGITS),
            ("number 1000000000001\nIt is far.", DIGITS),
            ("number\n14", DIGITS),
            ("number A=14\nIt is far.", DIGITS),
            ("number days=many\nIt is far.", DIGITS),
            ("number", DIGITS),
            ("number none\nI do not know.", DIGITS),
            ("number B\nI do not know.", DIGITS),
            ("number none", DIGITS),
            ("number B", DIGITS),
            ("number AB", DIGITS),
            ("number NUMBER\nIt is far.", TEMPLATE),
            ("number 14 days\nIt is far.", SAME_LINE),
            ("number 14\nIt is far.\n---\nIt is wet.", SEPARATOR),
            ("number 14 --because e99\nIt is far.", BECAUSE),
            ("14\nIt is far.", WORD),
            ("score A=14\nIt is far.", WORD),
        ],
    );
    let long = format!("number 14\n{}", "n".repeat(301));
    assert_eq!(
        relay(&mut play, 1, &long),
        "This text counts as 301 characters. The limit is 300. Shorten it and send it again."
    );
    let line = repair(&mut play, 1, "Hello.", "It is far.");
    assert_eq!(line, "number NUMBER");
    // A vote can name a fact from its card, and it needs no reason.
    play.show(2, vec![fact]);
    let vote = play.cast(2, &format!("number 0 --because {fact}"));
    let saved = receipt_for(&play, 2, Reply::Saved(vote));
    assert!(
        saved.starts_with(&format!("Saved {vote}: 0, because {fact}.\n")),
        "{saved}"
    );
}

fn receipt_for(play: &Play, n: u16, reply: Reply) -> String {
    let request = Request::Receipt(Receipt {
        reply,
        word: Some("t9m1-s1-word"),
        submitted_pass: false,
    });
    render(&play.talk, MAIN, Viewer::Seat(seat(n)), request)
        .unwrap()
        .text
}

/// Each kind and text that one answer of s1 adds.
fn added(play: &mut Play, answer: AnswerInput<'_>) -> Vec<(String, Act, String)> {
    let before = play.talk.entries().count();
    let reply = play.send(Input::Say(Say {
        code: &play.code(1),
        answer,
        door: Door::Relay,
    }));
    assert!(matches!(reply, Reply::Saved(_)), "{reply:?}");
    let rows = play.talk.entries().skip(before);
    rows.filter_map(|saved| match (&saved.row.action, &saved.row.data.value) {
        (Action::Say { kind, .. }, Payload::Say(act)) => {
            let body = saved.body.clone().unwrap_or_default();
            Some((kind.clone(), act.clone(), body))
        }
        _ => None,
    })
    .collect()
}

fn points(a: i16, b: i16, because: Vec<EntryNo>) -> Act {
    let letters = ["A", "B"].map(|letter| OptionId::parse(letter).unwrap());
    let scores = letters.into_iter().zip([a, b]).collect();
    Act::Score {
        scores,
        because,
        same: Vec::new(),
    }
}

#[test]
fn a_list_of_scores_with_a_small_fault_is_the_vote_that_it_says() {
    let reason = "North is level.";
    for list in [
        "score A=8 B=3",
        "score A=8, B=3",
        "score A: 8 B: 3",
        "score A: 8, B: 3",
        "A=8 B=3",
        "A=8, B=3",
        "A: 8 B: 3",
        "A: 8, B: 3",
        "B=3 A=8",
    ] {
        let vote = [("score".to_owned(), points(8, 3, vec![]), reason.to_owned())];
        let source = format!("{list}\n{reason}\n");
        assert_eq!(
            added(&mut at_vote(), AnswerInput::Relay(&source)),
            vote,
            "{list}"
        );
        let head: Vec<_> = list.split(' ').collect();
        let (head, body) = (&head[..], reason);
        assert_eq!(
            added(&mut at_vote(), AnswerInput::Cli { head, body }),
            vote,
            "{list}"
        );
    }
    let mut play = Play::open(3, false, 1);
    let fact = play.cast(1, "fact\nThe road is dry.");
    play.pass_due();
    play.pass_due();
    play.show(1, vec![fact]);
    let line = format!("A: 10, B: 0 --because {fact}");
    assert_eq!(
        added(&mut play, AnswerInput::Relay(&line)),
        [("score".to_owned(), points(10, 0, vec![fact]), String::new())]
    );
}

#[test]
fn a_pass_alone_has_a_few_forms_and_each_other_one_is_refused() {
    for word in ["pass", "Pass.", "PASS", "**pass**"] {
        for mut play in [Play::open(3, false, 1), at_vote(), at_objections()] {
            let pass = [("pass".to_owned(), Act::Pass, String::new())];
            let relay = format!("{word}\n");
            assert_eq!(
                added(&mut play.clone(), AnswerInput::Relay(&relay)),
                pass,
                "{word}"
            );
            let (head, body) = (&[word][..], "");
            assert_eq!(added(&mut play, AnswerInput::Cli { head, body }), pass);
        }
    }
    for wrong in [
        "Pass?",
        "\"pass\"",
        "*pass*",
        "**Pass.**",
        "**pass**.",
        "pass...",
        "pass!",
        "Pass. North is level.",
        "**pass** North is level.",
        "**pass**\nNorth is level.",
        "PASS\nscore A=8 B=3",
        "pass pass",
        "pass --to A",
    ] {
        check(&mut at_vote(), SCORE, &[(wrong, PASS)]);
    }
}

#[test]
fn a_text_on_the_line_of_its_first_word_is_that_text() {
    let texts = |kind: &str, texts: &[&str]| -> Vec<_> {
        let act = Act::Text {
            target: None,
            because: vec![],
        };
        let one = |text: &&str| (kind.to_owned(), act.clone(), (*text).to_owned());
        texts.iter().map(one).collect()
    };
    for (answer, expected) in [
        ("fact The road is dry.", &["The road is dry."][..]),
        ("fact The road is dry.\r\n\n", &["The road is dry."]),
        ("fact   The road is  dry.", &["The road is  dry."]),
        (
            "fact The road is dry.\n---\nThe bridge is open.",
            &["The road is dry.", "The bridge is open."],
        ),
        // The word goes out only if it stands alone on its line.
        (
            "fact\nThe road is dry.\n---\nfact\nThe bridge is open.\nIt has a gate.\n---\n fact \nIt rains.",
            &[
                "The road is dry.",
                "The bridge is open.\nIt has a gate.",
                "It rains.",
            ],
        ),
        (
            "fact\nThe road is dry.\n---\nfact or not, the bridge is open.",
            &["The road is dry.", "fact or not, the bridge is open."],
        ),
        (
            "fact\nThe road is dry.\n---\nFact\nThe bridge is open.",
            &["The road is dry.", "Fact\nThe bridge is open."],
        ),
    ] {
        let mut play = Play::open(3, false, 1);
        let saved = added(&mut play, AnswerInput::Relay(answer));
        assert_eq!(saved, texts("fact", expected), "{answer}");
    }
    let saved = added(&mut at_option(), AnswerInput::Relay("option Use a list"));
    assert_eq!(saved, texts("option", &["Use a list"]));
    let saved = added(
        &mut Play::open(3, false, 1),
        AnswerInput::Cli {
            head: &["fact"],
            body: "The road is dry.\n---\nfact\nThe bridge is open.",
        },
    );
    let expected = ["The road is dry.", "fact\nThe bridge is open."];
    assert_eq!(saved, texts("fact", &expected));
}

#[test]
fn a_text_with_two_meanings_is_refused() {
    let long = format!("fact {}", "n".repeat(301));
    let mut play = Play::open(3, false, 1);
    check(
        &mut play,
        FACT,
        &[
            ("The road is dry.", WORD),
            ("Fact The road is dry.", WORD),
            ("**fact** The road is dry.", WORD),
            ("A=8 B=3", WORD),
            ("A: the road is dry.", WORD),
            ("fact pass", PASS),
            ("fact Pass. I know nothing.", PASS),
            ("fact none", SAME_LINE),
            ("fact Road:\nIt is dry.", SAME_LINE),
            ("fact The road:\nIt is dry.", SAME_LINE),
            ("fact The road is dry. --because e1", SAME_LINE),
            ("fact --to A The road is dry.", SAME_LINE),
            ("fact A: 8 B: 3", SAME_LINE),
            ("fact The road is dry.\n---\n", SEPARATOR),
            ("fact\nThe road is dry.\n---\nfact", NO_TEXT),
            ("fact\nThe road is dry.\n---\nfact --to A\nIt is wet.", TO),
            ("fact your text, at most 300 characters", TEMPLATE),
        ],
    );
    assert!(relay(&mut play, 1, &format!("{long} n")).starts_with("This text counts as 303 "));

    check(
        &mut at_vote(),
        SCORE,
        &[
            // A list needs each letter one time, and one whole number for each.
            ("A=8\nNorth is level.", NUMBERS),
            ("A: 8\nB: 3", WORD),
            ("A: 8\nNorth is level.", NUMBERS),
            ("A=8 A=3", NUMBERS),
            ("A: 8 B:", NUMBERS),
            ("A: 8.5 B: 3", NUMBERS),
            ("A=8,5 B=3", NUMBERS),
            ("A=8, 5 B=3", WORD),
            ("A=8/10 B=3/10", NUMBERS),
            ("A=11 B=3", NUMBERS),
            ("A=8 B=3 C=2", NUMBERS),
            ("score A=8, B=3,", NUMBERS),
            ("score A=8,, B=3", NUMBERS),
            ("score A=8,B=3", NUMBERS),
            ("a=8 b=3", WORD),
            ("A:8 B:3", WORD),
            ("A 8 B 3", WORD),
            ("8 3", WORD),
            ("A=NUMBER B=NUMBER", TEMPLATE),
            ("A: NUMBER B: NUMBER", TEMPLATE),
            ("score: A=8 B=3", WORD),
            // The first line is a list only if nothing else is on it.
            ("A: 8 hours. B: 3 hours.", WORD),
            ("A=8 B=3 North is level.", WORD),
            ("A=8 B=3 --to A", TO),
            ("A=8 B=3 --because e4 e5", WORD),
            // The hall does not choose between two votes.
            ("A=8 B=3\nscore A=3 B=8\nSouth is dry.", WORD),
            ("A=8 B=3\nNorth is level.\nA: 3 B: 8", WORD),
            ("A=8 B=3\npass", WORD),
            ("score North is level.", NUMBERS),
        ],
    );
    check(
        &mut at_objections(),
        OBJECTION,
        &[
            ("objection The slope is steep.", SAME_LINE),
            ("A=8 B=3", WORD),
            (
                "objection --to A\nIt is steep.\n---\nobjection\nIt is wet.",
                TO,
            ),
        ],
    );
}

#[test]
fn a_number_has_no_near_form() {
    let (mut play, _) = at_number();
    check(
        &mut play,
        NUMBER,
        &[
            ("number 1,450\nIt is far.", DIGITS),
            ("number 14,\nIt is far.", DIGITS),
            ("number: 14\nIt is far.", WORD),
            ("A=14\nIt is far.", WORD),
            ("A: 14\nIt is far.", WORD),
        ],
    );
}

const SAME: &str = "The part --same is not valid. Give two or more letters from your card with = between them, each letter one time, such as --same A=B or --same A=B,C=D.";
const NO_SAME: &str = "The part --same is not valid here. Leave it out.";

/// A review at its vote, with one finding of each of the three reviewers.
fn at_review_vote() -> Play {
    let format = Format::builtin("review").unwrap();
    let mut play = Play::open_in(format, 4, false, 1, &[]);
    for n in 1..=3 {
        play.cast(n, &format!("finding\nPage {n} has no source."));
    }
    play.pass_due();
    play
}

#[test]
fn a_group_of_the_same_that_the_vote_can_not_take_is_refused_and_not_saved() {
    let example = "\nEach NUMBER is a whole number from 0 to 10. Use this first line:\nscore A=NUMBER B=NUMBER C=NUMBER";
    let mut play = at_review_vote();
    let head = "score A=9 B=4 C=9 --same";
    let lines = ["A", "A=D", "A=B,B=C", "A=A", "A=B,C"].map(|value| format!("{head} {value}"));
    let cases: Vec<_> = lines.iter().map(|line| (line.as_str(), SAME)).collect();
    check(&mut play, example, &cases);
    // A decision has no key for it.
    let mut play = at_vote();
    check(&mut play, SCORE, &[("score A=8 B=3 --same A=B", NO_SAME)]);
}

#[test]
fn a_saved_vote_has_the_groups_of_the_same_in_one_order() {
    let mut play = at_review_vote();
    let head = ["score", "A=9", "B=4", "C=9", "--same", "C=A"];
    let answer = AnswerInput::Cli {
        head: &head,
        body: "",
    };
    let [(_, Act::Score { same, .. }, _)] = &added(&mut play, answer)[..] else {
        panic!("No vote");
    };
    assert_eq!(
        same.iter().map(ToString::to_string).collect::<Vec<_>>(),
        ["A=C"]
    );
}
