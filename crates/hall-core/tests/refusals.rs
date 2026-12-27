//! What an agent reads after a wrong answer: the wrong part, and one right first line.
#![allow(clippy::unwrap_used)]

pub mod support;

use std::time::Duration;

use hall_core::engine::{Input, Refusal, Reply, Say};
use hall_core::entry::{Door, EntryNo};
use hall_core::format::Format;
use hall_core::talk::MAIN;
use hall_core::text::{Answer, AnswerError, AnswerInput, Fault};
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
const BECAUSE: &str = "The part --because is not valid. Name facts from your card, with only a comma between them, or leave it out.";
const NUMBERS: &str = "The numbers are not valid. Give each option on your card one number.";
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
            ("fact The road is dry.", SAME_LINE),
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
            ("option Use a list", SAME_LINE),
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
            ("score A=8, B=3\nNorth is level.", NUMBERS),
            ("score A=high B=low\nNorth is level.", NUMBERS),
            ("score A: 8 B: 3\nNorth is level.", NUMBERS),
            ("score A", NUMBERS),
            ("score A=8 B=3 North is level.", SAME_LINE),
            ("score A=8 B=3 --to A\nNorth is level.", TO),
            ("score A=8 B=3 --because e99\nNorth is level.", BECAUSE),
            ("score A=8 B=3 --because e4,\nNorth is level.", BECAUSE),
            ("score A=8 B=3 --because e4, North\nIt is level.", BECAUSE),
            ("score A=8 B=3 --because e4 e5\nNorth is level.", SAME_LINE),
            (
                "score A=8 B=3 --because e4,e5,e6,e7\nNorth is level.",
                "The part --because has too many facts. Name at most 3.",
            ),
            ("score A=8 B=3\nNorth is level.\n---\nIt is dry.", SEPARATOR),
            ("score A=NUMBER B=NUMBER\nNorth is level.", TEMPLATE),
            ("A=8 B=3\nNorth is level.", WORD),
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
