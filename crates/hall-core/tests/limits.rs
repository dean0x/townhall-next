#![allow(clippy::unwrap_used)]

pub mod support;

use hall_core::engine::{Refusal, Reply};
use hall_core::talk::{MAIN, Outcome};
use hall_core::view::{Request, Viewer, render};
use support::Play;

const BALLOT: &str = "score A=8 B=3\nNorth is level.";

fn add_facts(play: &mut Play, seats: u16) {
    for n in 1..=seats {
        play.cast(n, &format!("fact\nMap {n} shows a gate."));
    }
}

fn first(seats: u16) -> Play {
    let mut play = Play::open(seats, false, 1);
    add_facts(&mut play, seats);
    play.pass_due();
    play
}

fn reject_answer(play: &mut Play, n: u16, answer: &str) {
    let before = play.talk.clone();
    let head = answer.lines().next().unwrap();
    assert_eq!(play.say(&play.code(n), answer).exit(), 2, "{head}");
    assert!(play.talk == before, "A refused answer changed the talk");
}

#[test]
fn an_act_code_must_match_the_issued_seat_and_tag() {
    let mut play = Play::open(3, false, 1);
    let code = play.code(1);
    let other_seat = code.replacen("-s1-", "-s2-", 1);
    let mut other_tag = code.clone();
    let last = other_tag.pop().unwrap();
    other_tag.push(if last == '0' { '1' } else { '0' });
    let before = play.talk.clone();
    let fact = "fact\nThe map shows a gate.";

    for changed in [other_seat, other_tag] {
        assert_ne!(changed, code);
        assert_eq!(changed.len(), code.len());
        assert_eq!(play.say(&changed, fact), Refusal::Code.into());
        assert!(play.talk == before, "A refused code changed the talk");
    }
    assert!(matches!(play.say(&code, fact), Reply::Saved(_)));
}

#[test]
fn one_first_ballot_does_not_name_a_leader() {
    let mut play = first(3);
    let ballot = play.cast(1, BALLOT);
    play.pass_due();

    let result = play.talk.result(MAIN);
    assert_eq!(result.and_then(|r| r.outcome), Some(Outcome::TooFew));
    let result = result.unwrap();
    let first = result.first.as_ref().unwrap();
    assert_eq!(first.counted, [ballot]);
    assert!(first.top.is_empty());
    assert!(result.last.is_none());
}

#[test]
fn a_last_vote_below_half_does_not_name_a_winner() {
    for n in 3_u16..=50 {
        let mut play = first(n);
        for s in 1..=n {
            play.cast(s, BALLOT);
        }
        play.pass_due();
        let ballots = (1..n.div_ceil(2))
            .map(|s| play.cast(s, BALLOT))
            .collect::<Vec<_>>();
        play.pass_due();

        let result = play.talk.result(MAIN).unwrap();
        assert_eq!(result.outcome, Some(Outcome::TooFew), "{n} seats");
        let last = result.last.as_ref().unwrap();
        assert_eq!(last.counted, ballots, "{n} seats");
        assert!(last.top.is_empty(), "{n} seats");
        let view = render(&play.talk, MAIN, Viewer::Person, Request::ResultJson(())).unwrap();
        assert!(
            !view.text.contains("No last ballot prefers another option."),
            "{n} seats"
        );
    }
}

#[test]
fn a_ballot_needs_one_score_per_option_and_a_reason_within_the_limit() {
    let mut play = first(3);
    for invalid in [
        "score A=11 B=0\nNorth is level.",
        "score A=-1 B=10\nNorth is level.",
        "score A=0 B=10 C=5\nNorth is level.",
        "score A=0 C=10\nNorth is level.",
        "score A=0\nNorth is level.",
        &format!("score A=0 B=10\n{}", "é".repeat(301)),
    ] {
        reject_answer(&mut play, 1, invalid);
    }
    play.cast(1, &format!("score A=0 B=10\n{}", "é".repeat(300)));
}

#[test]
fn an_objection_act_allows_two_texts_of_up_to_300_characters() {
    let mut play = first(3);
    for s in 1..=3 {
        play.cast(s, BALLOT);
    }
    let two = format!(
        "objection --to A\n{}\n---\nobjection --to B\nThe slope is steep.",
        "é".repeat(300)
    );
    let three = format!("{two}\n---\nobjection --to B\nThe gate is narrow.");

    reject_answer(
        &mut play,
        1,
        &format!("objection --to A\n{}", "é".repeat(301)),
    );
    reject_answer(&mut play, 1, &three);
    play.cast(1, &two);
}

#[test]
fn a_ballot_can_name_three_facts_but_not_an_option() {
    let mut play = Play::open(4, false, 1);
    let facts = (1..=4)
        .map(|s| play.cast(s, &format!("fact\nMap {s} shows a gate.")))
        .collect::<Vec<_>>();
    play.pass_due();
    let (_, plan) = play.talk.current(MAIN).unwrap();
    let option = plan.options[0].entry;
    play.show(1, facts.iter().copied().chain([option]).collect());
    let [a, b, c, d] = facts.try_into().unwrap();

    reject_answer(
        &mut play,
        1,
        &format!("score A=8 B=3 --because {a},{b},{c},{d}\nNorth is level."),
    );
    reject_answer(
        &mut play,
        1,
        &format!("score A=8 B=3 --because {option}\nNorth is level."),
    );
    play.cast(
        1,
        &format!("score A=8 B=3 --because {a},{b},{c}\nNorth is level."),
    );
}

#[test]
fn an_act_can_answer_each_objection_once() {
    let mut play = Play::open(3, false, 1);
    add_facts(&mut play, 3);
    play.cast(2, "option\nFollow the river.");
    play.pass_due();
    for s in 1..=3 {
        play.cast(s, "score A=8 B=3 C=4\nNorth is level.");
    }
    let first = play.cast(1, "objection --to C\nThe bank is steep.");
    let second = play.cast(3, "objection --to C\nThe gate is narrow.");
    play.pass_due();
    let answer = format!("answer --to {first}\nThe bank has steps.");

    reject_answer(
        &mut play,
        2,
        &format!("{answer}\n---\nanswer --to {first}\nThe steps have a rail."),
    );
    play.cast(
        2,
        &format!("{answer}\n---\nanswer --to {second}\nThe gate has room for one person."),
    );
}

#[test]
fn only_the_ten_seats_that_can_fill_the_option_list_propose() {
    let mut play = Play::open(50, false, 1);
    add_facts(&mut play, 50);
    let due = play.talk.due(MAIN).unwrap();
    assert_eq!(due.place.step, 2);
    assert_eq!(due.seats.len(), 10);
    let proposals = due
        .seats
        .into_iter()
        .enumerate()
        .map(|(i, s)| play.cast(s.get(), &format!("option\nUse gate {}.", i + 1)))
        .collect::<Vec<_>>();

    let (place, plan) = play.talk.current(MAIN).unwrap();
    assert_eq!(place.step, 3);
    assert_eq!(plan.options.len(), 12);
    for (option, entry) in plan.options[2..].iter().zip(proposals) {
        assert_eq!(option.entry, entry);
    }
}

#[test]
fn twelve_given_options_go_straight_to_the_first_vote() {
    let options = [
        "North", "South", "East", "West", "Hill", "River", "Bridge", "Tunnel", "Canal", "Field",
        "Wood", "Road",
    ];
    let mut play = Play::open_with_options(50, false, 1, &options);
    add_facts(&mut play, 50);

    let (place, plan) = play.talk.current(MAIN).unwrap();
    assert_eq!(place.step, 3);
    assert_eq!(plan.options.len(), 12);
}
