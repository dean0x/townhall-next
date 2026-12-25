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

fn marked_deal(double: bool) -> TestResult {
    let (mut play, ids) = facts(13);
    let [a, b, c] = [ids[7], ids[8], ids[9]];
    for n in 1..=13 {
        let mut marks = match n {
            3 | 4 => vec![a, b],
            5 | 6 => vec![a, c],
            7 => vec![b, c],
            _ => vec![],
        };
        match n {
            3 | 4 if !double => marks.push(ids[0]),
            5 | 6 if !double => marks.push(ids[1]),
            11 | 12 if double => marks.extend(&ids[..2]),
            _ => {}
        }
        if marks.is_empty() {
            play.cast(n, NORTH);
            continue;
        }
        let reader = seat(n);
        for &id in &marks {
            let request = Request::ReadEntry(ReadEntry { id, word: "seat" });
            let entry = render(&play.talk, MAIN, Viewer::Seat(reader), request)?;
            record(&mut play, reader, entry)?;
        }
        let because = marks
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        play.cast(
            n,
            &format!("score A=8 B=2 --because {because}\nNorth is level."),
        );
    }
    let (_, plan) = play.talk.current(MAIN).ok_or("No discussion")?;
    let common = &plan.facts.common;
    assert_eq!(common.len(), 7);
    assert!(common.contains(&a));
    assert_eq!(
        common.iter().filter(|id| ids[..2].contains(id)).count(),
        usize::from(!double)
    );
    assert_eq!(
        [b, c].iter().filter(|id| common.contains(id)).count(),
        if double { 2 } else { 1 }
    );
    replay(&play.talk);
    Ok(())
}

#[test]
fn discussion_combines_marks_from_ballots_that_name_different_ids_of_a_fact() -> TestResult {
    marked_deal(false)
}

#[test]
fn discussion_counts_each_ballot_once_for_a_fact_with_two_ids() -> TestResult {
    marked_deal(true)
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
