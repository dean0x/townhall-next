pub mod support;

use std::time::Duration;

use hall_core::engine::Input;
use hall_core::entry::{Door, EntryNo, SeatId};
use hall_core::talk::{MAIN, Outcome, Talk};
use hall_core::view::{CliCard, Output, ReadEntry, Request, SeatCard, Viewer, render};
use support::{KEY, Play, replay, seat};

const NORTH: &str = "score A=8 B=2\nNorth is level.";
const SHARED: &str = "The road is closed.";

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn seat_card(reader: SeatId) -> SeatCard<'static> {
    SeatCard {
        seat: reader,
        key: &KEY,
        wait: false,
        elapsed: Duration::ZERO,
    }
}

fn relay(talk: &Talk, reader: SeatId) -> Result<Output, hall_core::view::ViewError> {
    render(
        talk,
        MAIN,
        Viewer::Seat(reader),
        Request::RelayCard(seat_card(reader)),
    )
}

fn record(play: &mut Play, reader: SeatId, output: Output) -> TestResult {
    let page = output.page.ok_or("No page")?;
    let reply = play.send(Input::Shown {
        place: page.place,
        order: page.order,
        seat: reader,
        shown: page.shown,
        door: Door::Relay,
    });
    assert_eq!(reply.exit(), 0);
    Ok(())
}

fn facts(seats: u16) -> (Play, Vec<EntryNo>) {
    let mut play = Play::open(seats, false, 1);
    let ids = (1..=seats)
        .map(|n| {
            let first = match n {
                1 => SHARED.to_owned(),
                2 => "the road  is closed".to_owned(),
                _ => format!("Map {n} shows a gate."),
            };
            play.cast(n, &format!("fact\n{first}\n---\nfact\nMap {n} shows a bridge.\n---\nfact\nMap {n} shows a pond."))
        })
        .collect();
    play.pass_due();
    (play, ids)
}

fn first_vote(play: &mut Play, seats: u16) {
    for n in 1..=seats {
        play.cast(n, NORTH);
    }
}

fn finish(play: &mut Play, seats: u16, missing: usize) -> TestResult {
    play.pass_due();
    first_vote(play, seats);
    let result = play.talk.result(MAIN).ok_or("No result")?;
    assert_eq!(result.outcome, Some(Outcome::Answered));
    assert_eq!(result.facts_not_shown, missing);
    replay(&play.talk);
    Ok(())
}

fn check_deal(seats: u16, partial_missing: usize) -> TestResult {
    let (mut play, ids) = facts(seats);
    first_vote(&mut play, seats);
    let group = play.talk.due(MAIN).ok_or("No group")?.seats;
    let mut partial = play.clone();
    let at_discussion = replay(&play.talk);
    let mut found = false;
    for reader in group {
        let output = relay(&play.talk, reader)?;
        let page_ids = &output.page.as_ref().ok_or("No card")?.shown.ids;
        if reader.get() > 2 && page_ids.iter().any(|id| ids[..2].contains(id)) {
            let [a, b] = [ids[0], ids[1]];
            let names = [
                format!("2 equal facts: {a}, {b}."),
                format!("2 equal facts: {b}, {a}."),
            ];
            assert!(names.iter().any(|line| output.text.contains(line)));
            assert!(page_ids.contains(&a) && page_ids.contains(&b));
            assert_eq!(output.text.to_lowercase().matches("the road").count(), 1);
            if !found {
                let replayed = relay(&at_discussion, reader)?;
                assert!(output.text == replayed.text, "The replay card changed");
                assert_eq!(
                    replayed.page.as_ref().ok_or("No replay card")?.shown.ids,
                    *page_ids
                );
                record(&mut partial, reader, replayed)?;
            }
            found = true;
        }
        record(&mut play, reader, output)?;
    }
    assert!(found, "No member outside the authors saw the joined fact");
    finish(&mut partial, seats, partial_missing)?;
    finish(&mut play, seats, 0)
}

#[test]
fn equal_facts_count_once_in_a_deal_for_thirteen_seats() -> TestResult {
    check_deal(13, 3)
}

#[test]
fn equal_facts_count_once_in_a_deal_for_fifty_seats() -> TestResult {
    check_deal(50, 113)
}

#[test]
fn a_member_who_reads_only_one_id_has_seen_the_joined_fact() -> TestResult {
    let (mut play, ids) = facts(13);
    first_vote(&mut play, 13);
    let group = play.talk.due(MAIN).ok_or("No group")?.seats;
    let reader = group
        .into_iter()
        .find(|reader| reader.get() > 2)
        .ok_or("No reader")?;
    let id = ids[1];
    let request = Request::ReadEntry(ReadEntry { id, word: "seat" });
    let output = render(&play.talk, MAIN, Viewer::Seat(reader), request)?;
    assert_eq!(output.page.as_ref().ok_or("No entry")?.shown.ids, [id]);
    record(&mut play, reader, output)?;
    finish(&mut play, 13, 37)
}

#[test]
fn cards_do_not_add_the_readers_own_id_to_an_equal_fact() -> TestResult {
    let (play, ids) = facts(13);
    for (reader, own, other) in [(seat(1), ids[0], ids[1]), (seat(2), ids[1], ids[0])] {
        let cli = CliCard {
            seat: seat_card(reader),
            word: "seat",
            end: "end",
            page: 1,
        };
        let output = render(
            &play.talk,
            MAIN,
            Viewer::Seat(reader),
            Request::CliCard(cli),
        )?;
        assert!(output.text.chars().count() <= 6_000);
        let page = output.page.ok_or("No page")?;
        assert_eq!(page.pages, 1);
        assert!(!page.shown.ids.contains(&own));
        assert!(page.shown.ids.contains(&other));
        assert!(!output.text.contains("2 equal facts:"));
    }
    Ok(())
}

/// Each seat gives the same scores and names the facts of these three seats.
fn name_facts(play: &mut Play, seats: u16, scores: &str, named: &[EntryNo]) {
    let because = named
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    for n in 1..=seats {
        play.show(n, named.to_vec());
        play.cast(
            n,
            &format!("score {scores} --because {because}\nNorth is level."),
        );
    }
}

/// The open step of both talks has one deal, and each card has the same facts.
fn check_same_facts(a: &Talk, b: &Talk) -> TestResult {
    let (place, first) = a.current(MAIN).ok_or("No step")?;
    let (other, second) = b.current(MAIN).ok_or("No step")?;
    assert_eq!(place, other);
    assert!(first.facts == second.facts, "The deals differ");
    for &reader in &first.eligible {
        let [a, b] = [relay(a, reader)?, relay(b, reader)?];
        let ids = a.page.ok_or("No card")?.shown.ids;
        assert!(ids.len() > 7);
        assert!(
            ids == b.page.ok_or("No card")?.shown.ids,
            "The facts on the card of {reader} differ"
        );
    }
    Ok(())
}

fn check_sealed_choice(seats: u16) -> TestResult {
    let (mut a, ids) = facts(seats);
    let mut b = a.clone();
    name_facts(&mut a, seats, "A=8 B=2", &ids[2..5]);
    name_facts(&mut b, seats, "A=2 B=8", &ids[9..12]);
    check_same_facts(&a.talk, &b.talk)?;
    let (_, plan) = a.talk.current(MAIN).ok_or("No discussion")?;
    assert_eq!(plan.facts.common.len(), 7);

    // A fact that an objection names is still the first one on each card of the last vote.
    let writer = plan.eligible[0];
    let fact = plan.facts.by_seat[&writer][0];
    for play in [&mut a, &mut b] {
        let card = relay(&play.talk, writer)?;
        record(play, writer, card)?;
        play.cast(
            writer.get(),
            &format!("objection --to A --because {fact}\nThe slope is steep."),
        );
        play.pass_due();
        play.pass_due();
    }
    check_same_facts(&a.talk, &b.talk)?;
    let (_, plan) = a.talk.current(MAIN).ok_or("No last vote")?;
    assert_eq!(plan.facts.by_seat.len(), usize::from(seats));
    assert!(plan.facts.by_seat.values().all(|card| card[0] == fact));
    replay(&a.talk);
    replay(&b.talk);
    Ok(())
}

#[test]
fn first_votes_do_not_choose_the_facts_of_a_card_for_thirteen_seats() -> TestResult {
    check_sealed_choice(13)
}

#[test]
fn first_votes_do_not_choose_the_facts_of_a_card_for_fifty_seats() -> TestResult {
    check_sealed_choice(50)
}

#[test]
fn an_option_author_owes_their_own_and_other_objections() -> TestResult {
    let mut play = Play::open(3, false, 1);
    for n in 1..=3 {
        play.cast(n, &format!("fact\nMap {n} shows a hill."));
    }
    play.cast(2, "option\nGo east past the gate.");
    play.pass_due();
    for n in 1..=3 {
        play.cast(n, "score A=8 B=2 C=1\nNorth is level.");
    }
    let another = play.cast(1, "objection --to C\nThe gate is too narrow.");
    let own = play.cast(2, "objection --to C\nThe gate closes at noon.");
    play.pass_due();

    let due = play.talk.due(MAIN).ok_or("No due seats")?;
    assert_eq!(due.place.lap, 2);
    assert_eq!(due.seats, [seat(2)]);
    let output = relay(&play.talk, seat(2))?;
    assert!(output.text.contains("YOU OWE 2 ANSWERS"));
    for id in [another, own] {
        assert!(
            output
                .text
                .contains(&format!("OBJECTION {id} to C. You wrote option C."))
        );
    }
    Ok(())
}
