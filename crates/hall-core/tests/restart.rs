#![allow(clippy::unwrap_used)]

mod support;

use std::time::Duration;

use hall_core::engine::{Control, GiveOrder, Input, NoAnswer, Refusal, Reply, Say, Stop};
use hall_core::entry::{Action, Arrival, Door, EntryNo};
use hall_core::format::Format;
use hall_core::talk::{MAIN, Outcome, Payload};
use hall_core::text::AnswerInput;
use hall_core::view::{Data, Receipt, Request, Viewer, render};
use support::{KEY, Play, replay, rid, seat};

const NORTH: &str = "score A=8 B=3\nNorth is level.";
const SOUTH: &str = "score A=1 B=9\nSouth is dry.";
const ORDER: &str = "Check the flood map.";
const FACT: &str = "fact\nThe map shows a bridge.";
const HOUR: u64 = 60 * 60;

fn step(play: &Play) -> (u16, u16) {
    let place = play.talk.current(MAIN).unwrap().0;
    (place.step, place.lap)
}

fn outcome(play: &Play) -> Option<Outcome> {
    play.talk.result(MAIN).and_then(|result| result.outcome)
}

fn votes(play: &mut Play, seats: u16, ballot: &str) -> Vec<EntryNo> {
    (1..=seats).map(|s| play.cast(s, ballot)).collect()
}

fn first(seats: u16, ruling: bool) -> Play {
    let mut play = Play::open(seats, ruling, 1);
    play.pass_due();
    play.pass_due();
    assert_eq!(step(&play), (3, 1));
    play
}

fn order(play: &mut Play, id: &str, from: Option<&str>) -> Reply {
    play.send(Input::Order(GiveOrder {
        id: rid(id),
        track: MAIN,
        actor: Control::Terminal,
        text: ORDER,
        from,
        retire: None,
    }))
}

fn receipt(play: &Play, n: u16, reply: Reply) -> hall_core::view::Output {
    render(
        &play.talk,
        MAIN,
        Viewer::Seat(seat(n)),
        Request::Receipt(Receipt {
            reply,
            word: Some("seat-word"),
            submitted_pass: false,
        }),
    )
    .unwrap()
}

#[test]
fn a_silent_seat_outside_the_group_does_not_hold_last() {
    let mut play = Play::open(14, false, 1);
    let missing = seat(9);
    for step in [1, 2] {
        for s in play.talk.due(MAIN).unwrap().seats {
            if s != missing {
                play.cast(s.get(), "pass");
            }
        }
        let current = play.talk.current(MAIN).unwrap().0;
        if current.step == step {
            play.send_at(Input::Limit(MAIN), 900);
        }
    }
    let first = play.talk.due(MAIN).unwrap();
    for s in first.seats {
        if s != missing {
            play.cast(s.get(), NORTH);
        }
    }
    if play.talk.current(MAIN).unwrap().0.step == 3 {
        play.send_at(Input::Limit(MAIN), 600);
    }
    assert_eq!(step(&play), (4, 1));
    assert!(!play.talk.due(MAIN).unwrap().seats.contains(&missing));
    play.pass_due();
    let last = play.talk.due(MAIN).unwrap();
    for s in last.seats {
        if s != missing {
            play.cast(s.get(), NORTH);
        }
    }
    assert_eq!(outcome(&play), Some(Outcome::Answered));
    assert!(!play.talk.close_for(last.place).unwrap().timed_out);
    replay(&play.talk);
}

#[test]
fn a_silent_debtor_that_acts_in_the_first_lap_holds_the_second_lap() {
    let mut play = Play::open(3, false, 1);
    play.pass_due();
    play.cast(2, "option\nTake the train.");
    play.cast(3, "option\nUse the ferry.");
    play.pass_due();
    votes(&mut play, 2, "score A=8 B=3 C=2 D=1\nNorth is level.");
    play.send_at(Input::Limit(MAIN), 600);
    assert!(!play.talk.due(MAIN).unwrap().holding.contains(&seat(3)));
    play.cast(3, "pass");
    play.cast(1, "objection --to C\nOne route runs once a week.\n---\nobjection --to D\nOne route is too narrow.");
    play.cast(2, "pass");
    let due = play.talk.due(MAIN).unwrap();
    assert_eq!((due.place.step, due.place.lap), (4, 2));
    assert!(due.holding.contains(&seat(3)));
    replay(&play.talk);
}

#[test]
fn a_sole_silent_debtor_holds_when_nobody_else_can_answer() {
    let mut play = Play::open(3, false, 1);
    play.pass_due();
    play.cast(3, "option\nUse the ferry.");
    play.pass_due();
    votes(&mut play, 2, "score A=8 B=3 C=2\nNorth is level.");
    play.send_at(Input::Limit(MAIN), 600);
    play.cast(1, "objection --to C\nThe ferry runs once a week.");
    play.cast(2, "pass");
    let due = play.talk.due(MAIN).unwrap();
    assert_eq!((due.place.step, due.place.lap), (4, 2));
    assert_eq!(due.holding, [seat(3)]);
}

fn reopening_line(play: &Play, from: &str, refusal: Reply) {
    let command = format!("hall order \"TEXT\" --talk t9m1 --from {from}");
    for request in [
        Request::ResultJson(()),
        Request::Watch(Duration::ZERO),
        Request::Why(None),
        Request::Receipt(Receipt {
            reply: refusal,
            word: None,
            submitted_pass: false,
        }),
    ] {
        let output = render(&play.talk, MAIN, Viewer::Person, request).unwrap();
        assert!(output.text.contains(&command), "{}", output.text);
        if let Some(Data::Result(data)) = output.data {
            assert_eq!(data.next, command);
        }
    }
}

#[test]
fn an_early_end_names_the_closed_step_in_the_reopen_command() {
    let mut play = Play::open(3, false, 1);
    play.cast(1, FACT);
    play.send_at(Input::Limit(MAIN), 900);
    assert_eq!(outcome(&play), Some(Outcome::TooFew));
    let before = play.talk.clone();
    let refusal = order(&mut play, "new-order", None);
    assert_eq!(refusal, Refusal::OrderStep.into());
    assert_eq!(order(&mut play, "new-order", Some("options")), refusal);
    assert!(play.talk == before);
    reopening_line(&play, "facts", refusal);
    assert!(matches!(
        order(&mut play, "new-order", Some("facts")),
        Reply::Ordered {
            restart: Some(1),
            ..
        }
    ));
    assert!(play.talk.result(MAIN).is_none());
    replay(&play.talk);
}

#[test]
fn an_order_takes_the_name_in_the_file_and_the_hall_prints_it_with_a_space() {
    let mut play = first(3, false);
    for wrong in ["first vote", "last_vote", "ruling", "elsewhere"] {
        let reply = order(&mut play, "new-order", Some(wrong));
        assert_eq!(reply, Refusal::OrderStep.into());
        let receipt = Request::Receipt(Receipt {
            reply,
            word: None,
            submitted_pass: false,
        });
        let output = render(&play.talk, MAIN, Viewer::Person, receipt).unwrap();
        assert_eq!(output.exit, 3);
        assert_eq!(
            output.text,
            "Not saved. That step can not start again. --from takes one of these names, if the step has started: facts, options, first_vote, objections, last_vote.\nRun hall due t9m1.\n"
        );
    }
    let reply = order(&mut play, "new-order", Some("first_vote"));
    let receipt = Request::Receipt(Receipt {
        reply,
        word: None,
        submitted_pass: false,
    });
    let output = render(&play.talk, MAIN, Viewer::Person, receipt).unwrap();
    let line = "Step first vote starts again. Votes that no longer count: 0.\n";
    assert!(output.text.contains(line), "{}", output.text);
}

#[test]
fn the_same_order_text_reopens_an_empty_vote_but_not_a_live_vote() {
    let mut play = first(3, false);
    let original = order(&mut play, "order-one", None);
    let Reply::Ordered {
        entry,
        order: 1,
        restart: Some(3),
        ..
    } = original
    else {
        panic!("Expected the first order to restart the vote");
    };
    let live = play.talk.clone();
    assert_eq!(
        order(&mut play, "order-two", Some("facts")),
        Reply::InForce { entry, order: 1 }
    );
    assert!(play.talk == live);
    play.pass_due();
    assert_eq!(outcome(&play), Some(Outcome::TooFew));
    let ended = play.talk.clone();
    assert_eq!(order(&mut play, "order-one", Some("facts")), original);
    assert!(play.talk == ended);
    let reopened = order(&mut play, "order-two", None);
    assert!(matches!(
        reopened,
        Reply::Ordered {
            order: 2,
            restart: Some(3),
            voided: 0,
            ..
        }
    ));
    assert_eq!(play.talk.orders().collect::<Vec<_>>(), [(1, entry)]);
    assert!(play.talk.result(MAIN).is_none());
    assert_eq!(play.talk.due(MAIN).unwrap().holding.len(), 3);
    let live = play.talk.clone();
    assert_eq!(order(&mut play, "order-two", None), reopened);
    assert!(play.talk == live);
    replay(&play.talk);
}

#[test]
fn an_absent_ruling_reopens_the_last_vote_not_the_ruling() {
    let mut play = first(3, true);
    votes(&mut play, 3, NORTH);
    play.pass_due();
    votes(&mut play, 3, NORTH);
    play.send_at(Input::Limit(MAIN), 72 * HOUR);
    assert_eq!(outcome(&play), Some(Outcome::NoRuling));
    let before = play.talk.clone();
    let refusal = order(&mut play, "new-order", Some("ruling"));
    assert_eq!(refusal, Refusal::OrderStep.into());
    assert!(play.talk == before);
    reopening_line(&play, "last_vote", refusal);
    assert!(matches!(
        order(&mut play, "new-order", None),
        Reply::Ordered {
            restart: Some(5),
            voided: 3,
            ..
        }
    ));
    assert!(play.talk.result(MAIN).is_none());
    replay(&play.talk);
}

fn late_text(play: &mut Play, code: &str, text: &str) -> EntryNo {
    let before = play.talk.time_used(MAIN).unwrap();
    let current = step(play);
    let reply = play.send_at(
        Input::Say(Say {
            code,
            answer: AnswerInput::Relay(text),
            door: Door::Relay,
        }),
        123,
    );
    let Reply::Late(id) = reply else {
        panic!("Expected a late text, got {reply:?}");
    };
    assert_eq!(reply.exit(), 3);
    assert!(matches!(
        play.talk.entry(id).unwrap().row.action,
        hall_core::entry::Action::Say {
            arrival: Arrival::Late,
            ..
        }
    ));
    assert_eq!(play.talk.time_used(MAIN), Some(before));
    assert_eq!(step(play), current);
    replay(&play.talk);
    id
}

#[test]
fn a_late_fact_after_all_passed_does_not_count_or_change_the_clock() {
    let mut play = Play::open(3, false, 1);
    play.cast(1, "pass");
    let code = play.code(1);
    play.pass_due();
    let id = late_text(&mut play, &code, FACT);
    let card = play.talk.card(MAIN, seat(2), &KEY, false).unwrap();
    assert!(!card.facts.contains(&id));
}

#[test]
fn a_late_option_after_all_passed_does_not_enter_the_vote() {
    let mut play = Play::open(3, false, 1);
    play.pass_due();
    play.cast(1, "pass");
    let code = play.code(1);
    play.pass_due();
    late_text(&mut play, &code, "option\nUse the ferry.");
    assert_eq!(play.talk.current(MAIN).unwrap().1.options.len(), 2);
}

#[test]
fn late_objections_and_answers_do_not_change_the_discussion() {
    let mut play = Play::open(3, false, 1);
    play.pass_due();
    play.cast(2, "option\nTake the ferry.");
    play.cast(3, "option\nTake the train.");
    play.pass_due();
    votes(&mut play, 3, "score A=8 B=3 C=2 D=1\nNorth is level.");
    play.cast(2, "pass");
    let objection_code = play.code(2);
    play.cast(1, "objection --to C\nThe ferry runs once a week.\n---\nobjection --to D\nThe train stops at noon.");
    play.cast(3, "pass");
    assert_eq!(step(&play), (4, 2));
    let late = late_text(
        &mut play,
        &objection_code,
        "objection --to A\nThe bridge is narrow.",
    );
    let plan = play.talk.current(MAIN).unwrap().1;
    assert_eq!(plan.debts.len(), 2);
    assert!(!plan.discussion.contains(&late));
    let target = plan
        .debts
        .iter()
        .find(|debt| debt.seat == seat(2))
        .unwrap()
        .objection;
    play.cast(2, "pass");
    let answer_code = play.code(2);
    play.cast(3, "pass");
    let late = late_text(
        &mut play,
        &answer_code,
        &format!("answer --to {target}\nThere is an afternoon route."),
    );
    assert!(
        !play
            .talk
            .current(MAIN)
            .unwrap()
            .1
            .discussion
            .contains(&late)
    );
}

#[test]
fn a_late_pass_or_changed_ballot_is_not_saved() {
    let mut play = first(3, false);
    play.cast(1, "pass");
    let code = play.code(1);
    play.cast(2, NORTH);
    play.cast(3, NORTH);
    let before = play.talk.clone();
    assert_eq!(play.say(&code, "pass"), Refusal::Closed.into());
    assert_eq!(play.say(&code, SOUTH), Refusal::Closed.into());
    assert!(play.talk == before);
}

#[test]
fn a_repeat_of_a_late_fact_says_that_it_does_not_count() {
    let mut play = Play::open(3, false, 1);
    let code = play.code(3);
    play.cast(1, FACT);
    play.cast(2, "fact\nThere is a signed detour.");
    play.send_at(Input::Limit(MAIN), 900);
    let id = late_text(&mut play, &code, FACT);
    let reply = play.say(&code, FACT);
    assert_eq!(reply, Reply::Saved(id));
    let out = receipt(&play, 3, reply);
    assert_eq!(out.exit, 0);
    assert_eq!(
        out.text,
        format!("Saved as {id}. It does not count.\nStop here.\n")
    );
}

#[test]
fn a_repeat_of_a_text_removed_by_an_order_says_that_it_does_not_count() {
    let mut play = Play::open(3, false, 1);
    let code = play.code(1);
    let saved = play.say(&code, FACT);
    let Reply::Saved(id) = saved else {
        panic!("Expected a saved fact");
    };
    let live = receipt(&play, 1, play.clone().say(&code, FACT));
    assert_eq!(live.text, format!("Saved as {id}.\nStop here.\n"));
    assert!(matches!(
        play.order(Some("facts")),
        Reply::Ordered {
            restart: Some(1),
            ..
        }
    ));
    let repeat = play.say(&code, FACT);
    assert_eq!(repeat, saved);
    let out = receipt(&play, 1, repeat);
    assert_eq!(out.exit, 0);
    assert_eq!(
        out.text,
        format!("Saved as {id}. It does not count.\nStop here.\n")
    );
}

#[test]
fn an_order_in_a_fifty_seat_discussion_voids_all_fifty_old_ballots() {
    let mut play = first(50, false);
    votes(&mut play, 50, NORTH);
    assert_eq!(step(&play), (4, 1));
    assert!(matches!(
        play.order(None),
        Reply::Ordered {
            restart: Some(3),
            voided: 50,
            ..
        }
    ));
    let due = play.talk.due(MAIN).unwrap();
    assert_eq!(due.seats.len(), 50);
    assert_eq!(due.holding.len(), 50);
    let new_first = votes(&mut play, 50, SOUTH);
    play.pass_due();
    let new_last = votes(&mut play, 50, SOUTH);
    let result = play.talk.result(MAIN).unwrap();
    assert_eq!(result.outcome, Some(Outcome::Answered));
    for (tally, ids) in [
        (result.first.as_ref().unwrap(), new_first),
        (result.last.as_ref().unwrap(), new_last),
    ] {
        assert_eq!(tally.counted, ids);
        assert_eq!(
            tally.points.iter().map(|p| p.sum).collect::<Vec<_>>(),
            [50, 450]
        );
    }
    replay(&play.talk);
}

#[test]
fn a_restarted_first_vote_is_held_by_a_seat_silent_in_option() {
    let mut play = Play::open(3, false, 1);
    play.pass_due();
    play.cast(1, "pass");
    play.cast(2, "pass");
    play.send_at(Input::Limit(MAIN), 900);
    assert!(!play.talk.due(MAIN).unwrap().holding.contains(&seat(3)));
    play.order(None);
    let due = play.talk.due(MAIN).unwrap();
    assert_eq!(due.holding.len(), 3);
    assert!(due.holding.contains(&seat(3)));
    votes(&mut play, 2, NORTH);
    assert_eq!(step(&play), (3, 1));
}

#[test]
fn a_new_ruling_is_still_due_after_seventy_one_hours() {
    let mut play = first(3, true);
    votes(&mut play, 3, NORTH);
    play.pass_due();
    votes(&mut play, 3, NORTH);
    play.send_at(
        Input::Join {
            track: MAIN,
            seat: seat(1),
            family: None,
            door: Door::Relay,
        },
        60 * HOUR,
    );
    assert_eq!(
        play.talk.time_used(MAIN).unwrap().0,
        Duration::from_secs(60 * HOUR)
    );
    assert!(matches!(
        play.order(None),
        Reply::Ordered {
            restart: Some(5),
            ..
        }
    ));
    votes(&mut play, 3, SOUTH);
    play.send_at(Input::Limit(MAIN), 71 * HOUR);
    assert!(play.talk.due(MAIN).unwrap().ruling);
    play.send_at(Input::Limit(MAIN), 72 * HOUR);
    assert_eq!(outcome(&play), Some(Outcome::NoRuling));
    replay(&play.talk);
}

#[test]
fn an_order_from_first_during_last_voids_ballots_from_both_votes() {
    let mut play = Play::open(3, false, 1);
    let fact = play.cast(1, FACT);
    play.pass_due();
    play.pass_due();
    play.show(1, vec![fact]);
    play.cast(
        1,
        &format!("score A=8 B=3 --because {fact}\nNorth is level."),
    );
    play.cast(2, NORTH);
    play.cast(3, NORTH);
    play.pass_due();
    play.cast(1, SOUTH);
    play.cast(2, SOUTH);
    assert!(matches!(
        play.order(Some("first_vote")),
        Reply::Ordered {
            restart: Some(3),
            voided: 5,
            ..
        }
    ));
    assert_eq!(step(&play), (3, 1));
    let new_first = votes(&mut play, 3, SOUTH);
    play.pass_due();
    votes(&mut play, 3, SOUTH);
    assert_eq!(
        play.talk
            .result(MAIN)
            .unwrap()
            .first
            .as_ref()
            .unwrap()
            .counted,
        new_first
    );
    replay(&play.talk);
}

fn no_answer(run: u32, step: u16, lap: u16, name: &str, seats: &[u16]) -> NoAnswer {
    NoAnswer {
        run,
        step,
        lap,
        name: name.into(),
        seats: seats.iter().copied().map(seat).collect(),
        by_lead: Vec::new(),
        by_person: Vec::new(),
    }
}

/// Check the list, and that both views show it. Return the text of `due`.
fn shows(play: &Play, expected: &[NoAnswer]) -> String {
    assert_eq!(play.talk.no_answers(MAIN), expected);
    let show = |request| render(&play.talk, MAIN, Viewer::Person, request).unwrap();
    let due = show(Request::DueJson(()));
    let result = show(Request::ResultJson(()));
    let (Some(Data::Due(data)), Some(Data::Result(end))) = (&due.data, &result.data) else {
        panic!("The views have no data.");
    };
    assert_eq!(data.no_answer, expected);
    assert_eq!(end.no_answer, expected);
    for text in [&due.text, &result.text] {
        let lines = text.matches("No answer in step").count();
        assert!(
            lines == expected.len() || (!end.ready && lines == 0),
            "{text}"
        );
    }
    due.text
}

#[test]
fn a_closed_step_names_each_seat_that_gave_no_answer() {
    let mut play = first(3, false);
    // Each seat passed two times, and a pass is an answer.
    shows(&play, &[]);
    votes(&mut play, 2, NORTH);
    shows(&play, &[]);
    play.send_at(Input::Limit(MAIN), 600);
    let vote = no_answer(0, 3, 1, "first vote", &[3]);
    let text = shows(&play, std::slice::from_ref(&vote));
    assert!(text.contains("\nNo answer in step 3 (first vote): s3.\nRun hall watch"));

    play.cast(1, "objection --to A\nThe slope is steep.");
    play.send_at(Input::Limit(MAIN), 600);
    let object = no_answer(0, 4, 1, "objections, round 1 of 2", &[2, 3]);
    let text = shows(&play, &[vote.clone(), object.clone()]);
    assert!(text.contains("\nNo answer in step 4 (objections, round 1 of 2): s2, s3.\n"));
    play.pass_due();
    for n in 1..=3 {
        play.cast(n, NORTH);
    }
    assert_eq!(outcome(&play), Some(Outcome::Answered));
    shows(&play, &[vote, object]);
    let result = render(&play.talk, MAIN, Viewer::Person, Request::ResultDetails(())).unwrap();
    assert!(result.text.contains("\nNo answer in step 3 (first vote): s3.\nNo answer in step 4 (objections, round 1 of 2): s2, s3.\nOpen objections: "));
    replay(&play.talk);
}

#[test]
fn a_restart_drops_only_the_lines_of_the_steps_that_start_again() {
    let mut play = Play::open(3, false, 1);
    play.cast(1, FACT);
    play.cast(2, "fact\nThe road is dry.");
    let code = play.code(3);
    play.send_at(Input::Limit(MAIN), 900);
    let fact = no_answer(0, 1, 1, "facts", &[3]);
    shows(&play, std::slice::from_ref(&fact));
    // A late text does not count, so the step still closed without this seat.
    let late = play.say(&code, "fact\nThe gate is shut.");
    assert!(matches!(late, Reply::Late(_)));
    shows(&play, std::slice::from_ref(&fact));
    play.pass_due();
    votes(&mut play, 2, NORTH);
    play.send_at(Input::Limit(MAIN), 600);
    let vote = no_answer(0, 3, 1, "first vote", &[3]);
    shows(&play, &[fact.clone(), vote]);
    assert_eq!(order(&mut play, "again", Some("first_vote")).exit(), 0);
    shows(&play, std::slice::from_ref(&fact));
    votes(&mut play, 2, NORTH);
    play.send_at(Input::Limit(MAIN), 600);
    shows(&play, &[fact, no_answer(1, 3, 1, "first vote", &[3])]);
    replay(&play.talk);
}

/// Compare each round of the rows with the state, before and after a replay.
fn check_rounds(play: &Play) {
    let saved = replay(&play.talk);
    for talk in [&play.talk, &saved] {
        let mut closed = 0;
        for start in talk.entries() {
            if !matches!(start.row.data.value, Payload::Start(_)) {
                continue;
            }
            let place = start.row.place;
            let row = talk
                .entries()
                .find(|row| row.row.place == place && matches!(row.row.action, Action::Close));
            let expected = row.map(|row| match &row.row.data.value {
                Payload::Close(close) => close,
                _ => panic!("No close in {}", row.n),
            });
            assert!(
                talk.close_for(place) == expected,
                "The close of {} differs",
                start.n
            );
            closed += usize::from(expected.is_some());
        }
        let rows = talk
            .entries()
            .filter(|row| matches!(row.row.action, Action::Close));
        assert_eq!(closed, rows.count());
        let due = talk.due(MAIN).unwrap();
        for n in 1..=4 {
            let is_due = (n <= 3).then(|| due.seats.contains(&seat(n)));
            assert_eq!(
                talk.is_due(MAIN, seat(n)),
                Some(is_due == Some(true)),
                "s{n}"
            );
        }
    }
}

#[test]
fn each_round_keeps_its_close_and_its_texts_after_a_restart() {
    let mut play = Play::open(3, true, 1);
    check_rounds(&play);
    let old = play.cast(1, FACT);
    let open = render(&play.talk, MAIN, Viewer::Person, Request::Why(None)).unwrap();
    assert!(!open.text.contains("The map shows a bridge."));
    play.pass_due();
    assert!(matches!(
        order(&mut play, "again", Some("facts")),
        Reply::Ordered { .. }
    ));
    let new = play.cast(1, "fact\nThe guide shows a gate.");
    check_rounds(&play);

    // The first round of facts is closed, and the second one is not.
    let saved = replay(&play.talk);
    for talk in [&play.talk, &saved] {
        let why = |id| render(talk, MAIN, Viewer::Person, Request::Why(Some(id))).unwrap();
        assert_eq!(
            why(old).text,
            format!(
                "{old} fact (does not count)\n{old} s1 | The map shows a bridge.\nRun hall result t9m1.\n"
            )
        );
        assert_eq!(why(new).text, "No entry to show.\nRun hall result t9m1.\n");
    }

    while play.talk.result(MAIN).is_none() {
        let is_vote = matches!(step(&play).0, 3 | 5);
        for n in play.talk.due(MAIN).unwrap().seats {
            play.cast(n.get(), if is_vote { NORTH } else { "pass" });
            check_rounds(&play);
        }
    }
    let mut stopped = Play::open(3, false, 1);
    stopped.cast(1, FACT);
    let stop = Stop {
        id: rid("stop"),
        track: MAIN,
        actor: Control::Terminal,
        reason: None,
    };
    assert!(matches!(stopped.send(Input::Stop(stop)), Reply::Saved(_)));
    check_rounds(&stopped);
    let shown = render(&play.talk, MAIN, Viewer::Person, Request::Why(None)).unwrap();
    assert!(shown.text.contains("The map shows a bridge."));
    assert!(shown.text.contains("The guide shows a gate."));
}

#[test]
fn a_review_vote_that_names_the_same_findings_gives_one_result_after_a_restart() {
    let format = Format::builtin("review").unwrap();
    let mut play = Play::open_in(format, 4, false, 1, &[]);
    for n in 1..=3 {
        play.cast(n, &format!("finding\nPage {n} has no source."));
    }
    play.cast(4, "pass");
    let vote = "score A=9 B=4 C=9 --same A=C";
    let shown = |play: &Play| {
        let request = Request::ResultJson(());
        let out = render(&play.talk, MAIN, Viewer::Person, request).unwrap();
        let Some(Data::Result(data)) = out.data else {
            panic!("No data");
        };
        format!("{:?}", data.same)
    };
    let mut straight = play.clone();
    votes(&mut straight, 3, vote);
    assert!(
        shown(&straight).contains("votes: 3"),
        "{}",
        shown(&straight)
    );

    // The process stops after one vote, and goes on from the saved rows.
    let mut resumed = play.clone();
    resumed.cast(1, vote);
    resumed.talk = replay(&resumed.talk);
    resumed.cast(2, vote);
    resumed.cast(3, vote);
    assert_eq!(shown(&resumed), shown(&straight));

    // An order starts the vote again, and the same votes join the same findings.
    play.cast(1, vote);
    assert_eq!(order(&mut play, "again", Some("vote")).exit(), 0);
    votes(&mut play, 3, vote);
    assert_eq!(shown(&play), shown(&straight));
    replay(&play.talk);
}
