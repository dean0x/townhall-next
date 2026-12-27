#![allow(clippy::unwrap_used)]

pub mod support;

use std::collections::BTreeSet;
use std::time::Duration;

use hall_core::check::OpenFault;
use hall_core::engine::{Card, Env, Input, Open, Refusal, Reply, Say, decide};
use hall_core::entry::{Action, Door, Entry, EntryNo, SeatId, TalkId};
use hall_core::format::Format;
use hall_core::integrity::format_sum;
use hall_core::talk::{Act, ApplyError, MAIN, Payload, Talk, apply};
use hall_core::text::{AnswerError, AnswerInput, Fault, OptionId};
use hall_core::view::{Receipt, Request, Viewer, render};
use support::{KEY, Play, replay, rid, seat};

const REVIEW: &str = include_str!("../formats/review.toml");
const DEBATE: &str = include_str!("../formats/debate.toml");
const RETRO: &str = include_str!("../formats/retro.toml");

fn format(source: &str) -> Format {
    Format::parse(source).unwrap_or_else(|err| panic!("{err}"))
}

fn play(source: &str, seats: u16, seed: u16, options: &[&str]) -> Play {
    Play::open_in(format(source), seats, false, seed, options)
}

fn card(play: &Play, n: u16) -> Card<'_> {
    play.talk.card(MAIN, seat(n), &KEY, false).unwrap()
}

/// The step and its round.
fn at(play: &Play) -> (u16, u16) {
    let (place, _) = play.talk.current(MAIN).unwrap();
    (place.step, place.lap)
}

fn due(play: &Play) -> BTreeSet<u16> {
    let due = play.talk.due(MAIN).unwrap();
    due.seats.into_iter().map(SeatId::get).collect()
}

fn letters(play: &Play) -> Vec<(String, EntryNo)> {
    let (_, plan) = play.talk.current(MAIN).unwrap();
    plan.options
        .iter()
        .map(|line| (line.label.to_string(), line.entry))
        .collect()
}

fn author(play: &Play, id: EntryNo) -> u16 {
    match &play.talk.entry(id).unwrap().row.action {
        Action::Say { key, .. } => key.seat.get(),
        _ => panic!("{id} is no text of a seat"),
    }
}

fn target(play: &Play, id: EntryNo) -> Option<EntryNo> {
    match &play.talk.entry(id).unwrap().row.data.value {
        Payload::Say(Act::Text { target, .. }) => *target,
        _ => panic!("{id} is no text"),
    }
}

fn refuse(play: &mut Play, n: u16, answer: &str, fault: Fault) {
    let code = play.code(n);
    let reply = play.say(&code, answer);
    let expected = Refusal::Answer(AnswerError::Form(fault));
    assert_eq!(reply, Reply::Refused(expected), "{answer}");
}

#[test]
fn open_refuses_numbers_that_do_not_fit_the_format_with_one_reason() {
    let large = REVIEW.replacen("max = 3", "max = 4", 1);
    let seats = |low, high| OpenFault::Seats { low, high };
    let cases: &[(&str, u16, bool, &[&str], OpenFault)] = &[
        (REVIEW, 2, false, &[], seats(3, 14)),
        (REVIEW, 15, false, &[], seats(3, 14)),
        (REVIEW, 5, true, &[], OpenFault::NoRuling),
        (REVIEW, 5, false, &["North"], OpenFault::NoOptions),
        (DEBATE, 4, false, &["North"], OpenFault::FewOptions),
        (
            DEBATE,
            4,
            false,
            &["North", "north."],
            OpenFault::FewOptions,
        ),
        (
            DEBATE,
            4,
            false,
            &["North", "South", "East"],
            OpenFault::ManyOptions { seats: 4, most: 2 },
        ),
        (
            &large,
            14,
            false,
            &[],
            OpenFault::Items {
                seats: 14,
                items: 52,
            },
        ),
    ];
    for &(source, seats, ruling, options, fault) in cases {
        let mut play = Play::open(3, false, 1);
        play.talk = Talk::new(TalkId::parse("t9m1").unwrap(), format(source));
        let reply = play.send(Input::Open(Open {
            id: rid("open"),
            question: "Where does the path go?",
            options,
            seats,
            width: 5,
            ruling,
            stay: false,
            again: false,
            door: Door::Terminal,
        }));
        assert_eq!(reply, Reply::Refused(Refusal::Numbers(fault)));
        assert_eq!(reply.exit(), 2);
        assert_eq!(play.talk.entries().count(), 0);
        let receipt = Request::Receipt(Receipt {
            reply,
            word: None,
            submitted_pass: false,
        });
        let output = render(&play.talk, MAIN, Viewer::Person, receipt).unwrap();
        assert_eq!((output.exit, output.text), (2, format!("{fault}\n")));
    }
}

#[test]
fn a_given_item_has_the_kind_of_the_format_and_takes_a_letter() {
    let mut play = play(DEBATE, 4, 1, &["North", "South"]);
    let kinds: Vec<_> = play
        .talk
        .entries()
        .filter(|row| row.row.data.value == Payload::GivenOption)
        .map(|row| match &row.row.action {
            Action::Record { kind } => kind.as_str(),
            _ => panic!("A given item is a record"),
        })
        .collect();
    assert_eq!(kinds, ["position", "position"]);
    let [(a, north), (b, _)] = letters(&play).try_into().unwrap();
    assert_eq!((a.as_str(), b.as_str()), ("A", "B"));
    for n in 1..=4 {
        play.cast(n, "score A=8 B=3\nNorth is level.");
    }
    refuse(
        &mut play,
        1,
        &format!("claim --to {north}\nNorth is level."),
        Fault::To,
    );
    let claim = play.cast(1, "claim --to A\nNorth is level.");
    assert_eq!(target(&play, claim), Some(north));
    play.pass_due();
    assert_eq!(at(&play), (3, 1));
    // A claim is no item, so it has a number and no letter.
    play.show(2, vec![claim]);
    refuse(
        &mut play,
        2,
        "objection --to A\nThe slope is steep.",
        Fault::To,
    );
    let objection = play.cast(2, &format!("objection --to {claim}\nThe slope is steep."));
    assert_eq!(target(&play, objection), Some(claim));
    replay(&play.talk);
}

#[test]
fn only_the_seats_of_the_role_write_and_the_last_seat_is_the_author() {
    let mut play = play(REVIEW, 5, 1, &[]);
    let reviewers = BTreeSet::from([1, 2, 3, 4]);
    assert_eq!(due(&play), reviewers);
    assert!(!card(&play, 5).due && card(&play, 5).code.is_none());
    for n in 1..=5 {
        let reply = play.send(Input::Join {
            track: MAIN,
            seat: seat(6 - n),
            family: Some("oak"),
            door: Door::Relay,
        });
        assert!(matches!(reply, Reply::Joined(_)));
    }
    play.cast(1, "finding\nPage 2 has no source.");
    assert!(matches!(play.order(None), Reply::Ordered { .. }));
    assert_eq!(due(&play), BTreeSet::from([2, 3, 4]));
    assert!(matches!(
        play.order(Some("findings")),
        Reply::Ordered { .. }
    ));
    assert_eq!(due(&play), reviewers);
    replay(&play.talk);
}

#[test]
fn the_letters_of_the_items_follow_the_lot_and_not_the_time() {
    let seats = |order: [u16; 4]| {
        let mut play = play(REVIEW, 5, 3, &[]);
        for n in order {
            play.cast(
                n,
                &format!("finding\nPage {n} is old.\n---\nfinding\nPage {n} is long."),
            );
        }
        let items = letters(&play);
        assert_eq!(items.len(), 8);
        items
            .into_iter()
            .map(|(_, id)| author(&play, id))
            .collect::<Vec<_>>()
    };
    let one = seats([1, 2, 3, 4]);
    assert_eq!(one, seats([4, 2, 1, 3]));
    assert!(one.chunks(2).all(|pair| pair[0] == pair[1]));
}

#[test]
fn material_with_any_name_is_on_each_card_and_can_be_named() {
    let mut play = play(RETRO, 3, 1, &[]);
    let events: BTreeSet<_> = (1..=3)
        .map(|n| play.cast(n, &format!("event\nThe build {n} was slow.")))
        .collect();
    assert_eq!(at(&play), (2, 1));
    for n in 1..=3 {
        let shown = card(&play, n).facts.to_vec();
        assert_eq!(shown.len(), 3);
        assert_eq!(shown.into_iter().collect::<BTreeSet<_>>(), events);
    }
    for n in 1..=3 {
        play.cast(n, &format!("action\nCache the build {n}."));
    }
    let event = *events.first().unwrap();
    let (_, action) = letters(&play)[0];
    play.show(1, vec![event, action]);
    let vote = |id| format!("score A=8 B=3 C=1 --because {id}\nIt saves time.");
    refuse(&mut play, 1, &vote(action), Fault::Because);
    play.cast(1, &vote(event));
}

/// The saved rows of a talk in another format, with another width.
fn load(talk: &Talk, format: Format, width: u16) -> Result<Talk, ApplyError> {
    let sum = format_sum(format.source().as_bytes());
    let mut loaded = Talk::new(talk.id().clone(), format);
    for saved in talk.entries() {
        let mut row = saved.row.clone();
        if let Payload::Open(roster) = &mut row.data.value {
            roster.format_sum = sum;
            roster.width = width;
        }
        let entry = Entry {
            row,
            n: saved.n,
            hash: saved.body.as_ref().map(|_| [1; 32]),
            sum: [2; 32],
        };
        apply(&mut loaded, entry, saved.body.clone())?;
    }
    Ok(loaded)
}

#[test]
fn the_width_can_be_larger_than_the_number_of_seats() {
    let talk = play(REVIEW, 14, 1, &[]).talk;
    for (width, expected) in [
        (0, Some(ApplyError::Row)),
        (1, None),
        (50, None),
        (51, Some(ApplyError::Row)),
    ] {
        let loaded = load(&talk, format(REVIEW), width);
        assert_eq!(loaded.err(), expected, "{width}");
    }
}

/// A review of 14 seats in a format that `open` refuses, because a reviewer can write 4 findings.
fn large_review() -> Play {
    let mut play = play(REVIEW, 14, 1, &[]);
    let large = format(&REVIEW.replacen("max = 3", "max = 4", 1));
    play.talk = load(&play.talk, large, 5).unwrap();
    for n in 1..=10 {
        let texts: Vec<_> = (1..=4)
            .map(|i| format!("finding\nPage {i} of part {n} is old."))
            .collect();
        play.cast(n, &texts.join("\n---\n"));
    }
    play.cast(11, "pass");
    play.cast(12, "pass");
    play
}

#[test]
fn forty_items_have_letters_and_one_more_is_an_error() {
    let mut play = large_review();
    let code = play.code(13);
    let last = Say {
        code: &code,
        answer: AnswerInput::Relay("finding\nPage 5 is old."),
        door: Door::Relay,
    };
    let env = Env {
        at: play.wall,
        since_last: Duration::ZERO,
        key: &KEY,
        seed: &[1; 32],
    };
    let refused = decide(&play.talk, Input::Say(last), &env);
    assert_eq!(refused.err(), Some(ApplyError::Rules));
    play.cast(13, "pass");
    let items = letters(&play);
    assert_eq!(items.len(), 40);
    assert_eq!(items[39].0, "AN");
    assert_eq!(OptionId::new(39).unwrap().to_string(), "AN");
}
