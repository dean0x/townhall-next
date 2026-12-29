#![allow(clippy::unwrap_used)]

mod support;

use hall_core::engine::{Control, GiveOrder, Input, NoAnswer, Refusal, Reply, Silent, Stop};
use hall_core::entry::{Door, EntryNo, Place, SeatId};
use hall_core::talk::{MAIN, Outcome};
use hall_core::view::{Receipt, Request, Viewer, render};
use support::{Play, replay, rid, seat};

const NORTH: &str = "score A=8 B=3\nNorth is level.";
const FACT: &str = "fact\nThe map shows a bridge.";
const LEAD: Control = Control::Lead(Door::Relay);

fn here(play: &Play) -> (Place, u32) {
    let (place, _) = play.talk.current(MAIN).unwrap();
    (place, play.talk.newest_order())
}

fn at(play: &Play) -> (u16, u16) {
    let place = here(play).0;
    (place.step, place.lap)
}

fn send(play: &mut Play, n: u16, actor: Control, at: Option<(Place, u32)>) -> Reply {
    play.send(Input::Silent(Silent {
        track: MAIN,
        seat: seat(n),
        actor,
        at,
    }))
}

fn silent(play: &mut Play, n: u16) -> EntryNo {
    let now = here(play);
    let Reply::Saved(id) = send(play, n, LEAD, Some(now)) else {
        panic!("The act for s{n} was not saved.");
    };
    id
}

fn refused(reply: Reply, expected: Refusal, exit: u8) {
    assert_eq!(reply, Reply::Refused(expected));
    assert_eq!(reply.exit(), exit);
}

fn sorted(mut seats: Vec<SeatId>) -> Vec<u16> {
    seats.sort_unstable();
    seats.into_iter().map(SeatId::get).collect()
}

fn holding(play: &Play) -> Vec<u16> {
    sorted(play.talk.due(MAIN).unwrap().holding)
}

fn due(play: &Play) -> Vec<u16> {
    sorted(play.talk.due(MAIN).unwrap().seats)
}

fn outcome(play: &Play) -> Option<Outcome> {
    play.talk.result(MAIN).and_then(|result| result.outcome)
}

fn show(play: &Play, request: Request<'_>) -> String {
    render(&play.talk, MAIN, Viewer::Person, request)
        .unwrap()
        .text
}

/// Go to a later step. Each seat passes the steps before the votes.
fn vote() -> Play {
    let mut play = Play::open(3, false, 1);
    play.pass_due();
    play.pass_due();
    assert_eq!(at(&play), (3, 1));
    play
}

fn objections() -> Play {
    let mut play = vote();
    for n in 1..=3 {
        play.cast(n, NORTH);
    }
    assert_eq!(at(&play), (4, 1));
    play
}

#[test]
fn a_step_closes_when_each_seat_answered_or_is_silent() {
    for last in [false, true] {
        let mut play = Play::open(3, false, 1);
        let fact = here(&play).0;
        if last {
            play.cast(1, FACT);
            play.cast(2, "pass");
            assert_eq!(at(&play), (1, 1));
            silent(&mut play, 3);
        } else {
            silent(&mut play, 3);
            assert_eq!(due(&play), [1, 2, 3]);
            assert_eq!(holding(&play), [1, 2]);
            play.cast(1, FACT);
            assert_eq!(at(&play), (1, 1));
            play.cast(2, "pass");
        }
        assert_eq!(at(&play), (2, 1));
        assert!(!play.talk.close_for(fact).unwrap().timed_out);
        // The seat does not hold the next step, but it can act there. Then it holds again.
        assert_eq!(due(&play), [1, 2, 3]);
        assert_eq!(holding(&play), [1, 2]);
        play.cast(3, "pass");
        play.cast(1, "pass");
        play.cast(2, "pass");
        assert_eq!(at(&play), (3, 1));
        assert_eq!(holding(&play), [1, 2, 3]);
        replay(&play.talk);
    }
}

#[test]
fn a_silent_seat_can_answer_until_the_step_closes() {
    let mut play = vote();
    let id = silent(&mut play, 3);
    let vote = here(&play).0;
    play.cast(1, NORTH);
    // It still gets its card.
    play.show(3, Vec::new());
    let answer = play.cast(3, NORTH);
    assert_eq!(at(&play), (3, 1));
    play.cast(2, NORTH);
    assert_eq!(at(&play), (4, 1));
    let counted = &play.talk.close_for(vote).unwrap().counted;
    assert_eq!(counted.len(), 3);
    assert!(counted.contains(&answer));
    assert_eq!(play.talk.no_answers(MAIN), []);
    let line = format!("{id} silent (does not count): s3 gives no answer in step 3 (first vote).");
    assert!(show(&play, Request::Why(None)).contains(&line));
    replay(&play.talk);
}

#[test]
fn an_order_voids_the_act_and_an_act_from_before_it_is_refused() {
    // The first order restarts nothing, because no vote started.
    let mut play = Play::open(3, false, 1);
    let old = here(&play);
    let id = silent(&mut play, 3);
    assert!(matches!(
        play.order(None),
        Reply::Ordered { restart: None, .. }
    ));
    assert_eq!(holding(&play), [1, 2, 3]);
    assert!(show(&play, Request::Why(Some(id))).contains("silent (does not count): s3"));
    for n in [2, 3] {
        refused(send(&mut play, n, LEAD, Some(old)), Refusal::Closed, 3);
    }
    play.cast(1, FACT);
    play.cast(2, FACT);
    assert_eq!(at(&play), (1, 1));
    assert_ne!(silent(&mut play, 3), id);
    assert_eq!(at(&play), (2, 1));
    play.pass_due();

    let old = here(&play);
    silent(&mut play, 3);
    assert!(matches!(
        play.order(None),
        Reply::Ordered {
            restart: Some(3),
            ..
        }
    ));
    assert_eq!(holding(&play), [1, 2, 3]);
    refused(send(&mut play, 3, LEAD, Some(old)), Refusal::Closed, 3);
    replay(&play.talk);
}

#[test]
fn a_repeat_gives_the_same_entry_also_after_the_step_closed() {
    let mut play = Play::open(3, false, 1);
    let seen = here(&play);
    let id = silent(&mut play, 3);
    assert_eq!(send(&mut play, 3, LEAD, None), Reply::Saved(id));
    play.cast(1, FACT);
    play.cast(2, FACT);
    assert_eq!(at(&play), (2, 1));
    let rows = play.talk.entries().count();
    assert_eq!(send(&mut play, 3, LEAD, Some(seen)), Reply::Saved(id));
    refused(send(&mut play, 1, LEAD, Some(seen)), Refusal::Closed, 3);
    assert_eq!(play.talk.entries().count(), rows);
}

#[test]
fn a_talk_with_only_silent_seats_ends_with_too_few() {
    // The step of the objections needs no answer. At its time limit it still goes on.
    let mut late = objections();
    silent(&mut late, 1);
    late.send_at(Input::Limit(MAIN), 599);
    assert_eq!(at(&late), (4, 1));
    late.send_at(Input::Limit(MAIN), 600);
    assert_eq!((at(&late), outcome(&late)), ((5, 1), None));

    // The given options are enough for the second step, but nobody is left to go on.
    let mut option = Play::open(3, false, 1);
    option.pass_due();
    for (mut play, step, name) in [
        (Play::open(3, false, 1), 1, "facts"),
        (option, 2, "options"),
        (vote(), 3, "first vote"),
        (objections(), 4, "objections, round 1 of 2"),
    ] {
        silent(&mut play, 1);
        silent(&mut play, 2);
        assert_eq!((at(&play), outcome(&play)), ((step, 1), None));
        assert_eq!(holding(&play), [3]);
        silent(&mut play, 3);
        assert_eq!(outcome(&play), Some(Outcome::TooFew), "{name}");
        let line = format!("No answer in step {step} ({name}): s1, s2, s3.");
        assert!(show(&play, Request::ResultDetails(())).contains(&line));
        replay(&play.talk);
        let text = "Ask each seat again.";
        let again = play.send(Input::Order(GiveOrder {
            id: rid("again"),
            track: MAIN,
            actor: Control::Terminal,
            text,
            from: Some(["facts", "options", "first_vote", "objections"][usize::from(step) - 1]),
            retire: None,
        }));
        assert_eq!(again.exit(), 0);
        assert_eq!(holding(&play), [1, 2, 3]);
        replay(&play.talk);
    }
}

#[test]
fn a_step_with_no_answer_waits_for_a_seat_that_does_not_hold_it() {
    let mut play = Play::open(3, false, 1);
    play.cast(1, FACT);
    play.cast(2, FACT);
    silent(&mut play, 3);
    assert_eq!(holding(&play), [1, 2]);
    silent(&mut play, 1);
    silent(&mut play, 2);
    assert_eq!((at(&play), holding(&play)), ((2, 1), vec![3]));
    play.cast(3, "pass");
    assert_eq!((at(&play), outcome(&play)), ((3, 1), None));
    replay(&play.talk);
}

#[test]
fn a_second_round_with_only_silent_seats_goes_on_to_the_last_vote() {
    let mut play = objections();
    play.cast(1, "objection --to A\nThe slope is steep.");
    play.cast(2, "pass");
    play.cast(3, "pass");
    assert_eq!(at(&play), (4, 2));
    let asked = due(&play);
    assert_eq!(asked.len(), 1);
    // A seat without a part in this round can not be silent in it.
    let other = (1..=3).find(|n| !asked.contains(n)).unwrap();
    refused(send(&mut play, other, LEAD, None), Refusal::NotDue, 3);
    silent(&mut play, asked[0]);
    assert_eq!((at(&play), outcome(&play)), ((5, 1), None));
    replay(&play.talk);
}

#[test]
fn the_result_for_a_person_names_an_agent_with_no_answer_in_a_later_round() {
    let mut play = objections();
    play.cast(1, "objection --to A\nThe slope is steep.");
    play.cast(2, "pass");
    // The count of voters shows a seat of the first round, so no line names it.
    silent(&mut play, 3);
    assert_eq!(at(&play), (4, 2));
    let n = due(&play)[0];
    silent(&mut play, n);
    // The vote does not wait for seat 3, so it closes after the other two.
    play.cast(1, NORTH);
    play.cast(2, NORTH);
    let text = show(&play, Request::ResultPerson(()));
    let line = format!("\nAgent {n} gave no answer in objections, round 2 of 2.\nDetails: ");
    assert!(text.contains(&line), "{text}");
    assert_eq!(text.matches("gave no answer").count(), 1, "{text}");
}

#[test]
fn an_act_for_a_seat_that_owes_no_answer_is_refused() {
    let mut play = Play::open(3, false, 1);
    play.cast(1, "pass");
    let rows = play.talk.entries().count();
    let reply = send(&mut play, 1, LEAD, None);
    refused(reply, Refusal::NotDue, 3);
    let text = show(
        &play,
        Request::Receipt(Receipt {
            reply,
            word: None,
            submitted_pass: false,
        }),
    );
    assert_eq!(
        text,
        "Not saved. This seat owes no answer in this step.\nRun hall due t9m1.\n"
    );
    refused(send(&mut play, 4, LEAD, None), Refusal::NoSeat, 2);
    let mut wrong = here(&play);
    wrong.0.step = 2;
    refused(send(&mut play, 2, LEAD, Some(wrong)), Refusal::Closed, 3);
    assert_eq!(play.talk.entries().count(), rows);
    let stop = Input::Stop(Stop {
        id: rid("stop"),
        track: MAIN,
        actor: LEAD,
        reason: None,
    });
    assert_eq!(play.send(stop).exit(), 0);
    let ended = Refusal::Ended(Outcome::Stopped);
    refused(send(&mut play, 2, LEAD, None), ended, 6);
}

#[test]
fn the_views_name_who_saved_the_act() {
    let mut play = Play::open(5, false, 1);
    play.cast(1, FACT);
    play.cast(2, FACT);
    let by_lead = silent(&mut play, 4);
    let Reply::Saved(by_person) = send(&mut play, 5, Control::Terminal, None) else {
        panic!("The act of a person was not saved.");
    };
    let receipt = show(
        &play,
        Request::Receipt(Receipt {
            reply: Reply::Saved(by_person),
            word: None,
            submitted_pass: false,
        }),
    );
    assert!(receipt.starts_with(&format!("Saved as {by_person} (person, terminal).\n")));
    play.send_at(Input::Limit(MAIN), 900);
    let expected = NoAnswer {
        run: 0,
        step: 1,
        lap: 1,
        name: "facts".into(),
        seats: vec![seat(3), seat(4), seat(5)],
        by_lead: vec![seat(4)],
        by_person: vec![seat(5)],
    };
    assert_eq!(play.talk.no_answers(MAIN), [expected]);
    let line = "No answer in step 1 (facts): s3, s4, s5. The lead saved this for s4. A person saved this for s5.\n";
    assert!(show(&play, Request::Due(())).contains(line));
    let why = show(&play, Request::Why(None));
    for (id, n, who) in [
        (by_lead, 4, "lead, agent"),
        (by_person, 5, "person, terminal"),
    ] {
        let line =
            format!("{id} silent: s{n} gives no answer in step 1 (facts). Saved by: {who}.\n");
        assert!(why.contains(&line), "{why}");
    }
}

/// Seats 1 to `n` pass, and the others give no answer before the time limit of the step.
fn only_pass(play: &mut Play, n: u16) {
    for n in 1..=n {
        play.cast(n, "pass");
    }
    let step = at(play);
    play.send_at(Input::Limit(MAIN), 900);
    assert_ne!(at(play), step);
}

#[test]
fn a_vote_waits_for_all_seats_if_too_few_answered_before_it() {
    // The first vote needs 2 ballots.
    let mut first = Play::open(3, false, 1);
    first.pass_due();
    only_pass(&mut first, 1);
    assert_eq!((at(&first), holding(&first)), ((3, 1), vec![1, 2, 3]));
    first.cast(1, NORTH);
    assert_eq!((at(&first), holding(&first)), ((3, 1), vec![2, 3]));
    let mut late = first.clone();
    first.cast(2, NORTH);
    first.cast(3, NORTH);
    assert_eq!((at(&first), outcome(&first)), ((4, 1), None));
    replay(&first.talk);

    // Without a second ballot, only the time limit ends the talk.
    late.send_at(Input::Limit(MAIN), 599);
    assert_eq!((at(&late), outcome(&late)), ((3, 1), None));
    late.send_at(Input::Limit(MAIN), 600);
    assert_eq!(outcome(&late), Some(Outcome::TooFew));
    replay(&late.talk);

    // The last vote of 5 seats needs 3 ballots.
    for (answered, holds) in [(1, 5), (2, 5), (3, 3)] {
        let mut last = Play::open(5, false, 1);
        last.pass_due();
        last.pass_due();
        for n in 1..=5 {
            last.cast(n, NORTH);
        }
        only_pass(&mut last, answered);
        assert_eq!(at(&last), (5, 1));
        assert_eq!(holding(&last), (1..=holds).collect::<Vec<_>>());
        for n in 1..=3 {
            assert_eq!(outcome(&last), None);
            last.cast(n, NORTH);
        }
        assert_eq!(outcome(&last).is_some(), holds == 3);
        replay(&last.talk);
    }
}

#[test]
fn a_silent_seat_does_not_hold_a_vote_that_waits_for_all_seats() {
    let mut play = Play::open(3, false, 1);
    play.pass_due();
    only_pass(&mut play, 1);
    silent(&mut play, 3);
    assert_eq!(holding(&play), [1, 2]);
    play.cast(1, NORTH);
    play.cast(2, NORTH);
    assert_eq!((at(&play), outcome(&play)), ((4, 1), None));
    replay(&play.talk);
}
