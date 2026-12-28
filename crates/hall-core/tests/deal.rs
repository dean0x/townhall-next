pub mod support;

use std::time::Duration;

use hall_core::engine::Input;
use hall_core::entry::{Door, EntryNo, SeatId};
use hall_core::format::Format;
use hall_core::talk::{MAIN, Outcome, Payload, Talk};
use hall_core::view::{CliCard, Output, ReadEntry, Request, SeatCard, Viewer, render};
use support::{KEY, Play, replay, seat};

const NORTH: &str = "score A=8 B=2\nNorth is level.";
const SHARED: &str = "The road is closed.";

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn builtin(name: &str) -> Format {
    Format::builtin(name).unwrap_or_else(|err| panic!("Invalid format: {err:?}"))
}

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

/// The first bytes of a hash over each deal of a talk, in the order of the rows.
fn deals(talk: &Talk) -> String {
    let mut hash = blake3::Hasher::new();
    for row in talk.entries() {
        let Payload::Start(plan) = &row.row.data.value else {
            continue;
        };
        for (reader, ids) in std::iter::once(&plan.facts)
            .chain(&plan.more)
            .flat_map(|deal| &deal.by_seat)
        {
            hash.update(&reader.get().to_le_bytes());
            for id in ids {
                hash.update(&id.get().to_le_bytes());
            }
            hash.update(&[0; 8]);
        }
    }
    hash.finalize().to_hex()[..16].to_owned()
}

/// The hashes come from a build with a plain stable sort. Facts with an equal load keep the order of
/// the lot, so a saved seed gives the same cards in each build.
#[test]
fn an_old_seed_gives_the_same_deal() {
    let hashes = [(13, 1), (50, 1), (50, 3), (500, 1), (500, 3)].map(|(seats, groups)| {
        let options = ["North", "South"];
        let mut play =
            Play::open_groups(builtin("decision"), (seats, groups), false, 7, &options);
        for n in 1..=seats {
            let road = n % 10;
            play.cast(n, &format!("fact\nMap {n} shows a gate.\n---\nfact\nRoad {road} is closed.\n---\nfact\nMap {n} shows a pond."));
        }
        play.pass_due();
        first_vote(&mut play, seats);
        play.pass_due();
        let step = play.talk.current(MAIN).map(|(place, _)| place.step);
        assert_eq!(step, Some(5), "{seats} seats");
        deals(&play.talk)
    });
    let saved = [
        "faddac58e4d84b68",
        "a5f6abdb3169f0a6",
        "979a0287c8c9c7af",
        "ddc0fcada64ff0e2",
        "4f5898d40bc14e1d",
    ];
    assert_eq!(hashes, saved);
}

fn ids_of(output: &Output) -> &[EntryNo] {
    output.page.as_ref().map_or(&[], |page| &page.shown.ids)
}

/// The ids in the text after each of these words, as an agent reads them.
fn ids_after(text: &str, words: &str) -> Vec<String> {
    let id = |rest: &str| {
        let end = rest.find(|c: char| !c.is_ascii_alphanumeric());
        rest[..end.unwrap_or(rest.len())].to_owned()
    };
    text.split(words).skip(1).map(id).collect()
}

/// A talk in the first step after the facts. Each seat wrote the shared fact and one of its own.
fn one_shared_fact(name: &str, seats: u16, groups: u16) -> (Play, Vec<EntryNo>) {
    let options: &[&str] = if name == "decision" {
        &["North", "South"]
    } else {
        &[]
    };
    let mut play = Play::open_groups(builtin(name), (seats, groups), false, 3, options);
    let ids = (1..=seats)
        .map(|n| {
            play.cast(
                n,
                &format!("fact\n{SHARED}\n---\nfact\nMap {n} shows a gate."),
            )
        })
        .collect();
    (play, ids)
}

#[test]
fn five_hundred_equal_facts_stop_no_card_and_print_one_time() -> TestResult {
    for (name, groups, vote) in [
        ("decision", 1, "score A=8 B=2"),
        ("decision", 3, "score A=8 B=2"),
        ("forecast", 1, "number 40"),
    ] {
        let (mut play, equal) = one_shared_fact(name, 500, groups);
        if name == "decision" {
            play.pass_due();
        }
        let mut cards = 0;
        while play.talk.result(MAIN).is_none() {
            let due = play.talk.due(MAIN).ok_or("No step")?;
            for &reader in &due.seats {
                let card = relay(&play.talk, reader)?;
                let named: Vec<_> = ids_of(&card)
                    .iter()
                    .filter(|id| equal.contains(id))
                    .collect();
                if named.is_empty() {
                    continue;
                }
                cards += 1;
                assert_eq!(card.text.matches(SHARED).count(), 1);
                assert_eq!(named.len(), 3);
                assert!(card.text.contains("\n499 equal facts: e"));
                assert!(card.text.contains(" and 496 more.\n"));
                for id in named {
                    assert!(
                        card.text.contains(&id.to_string()),
                        "{id} is not on the card"
                    );
                }
                record(&mut play, reader, card)?;
            }
            let mut answer = vote.to_owned();
            if play.talk.format().steps()[usize::from(due.place.step) - 1].name == "objections" {
                answer = "pass".into();
            } else {
                answer.push_str("\nThe road is long.");
            }
            for reader in due.seats {
                play.cast(reader.get(), &answer);
            }
        }
        assert!(cards > 20, "Only {cards} cards show the fact");
        replay(&play.talk);
    }
    Ok(())
}

#[test]
fn an_answer_can_name_only_an_equal_fact_that_the_card_printed() -> TestResult {
    let (mut play, equal) = one_shared_fact("forecast", 500, 1);
    let mut found = None;
    for n in 1..=500 {
        let card = relay(&play.talk, seat(n))?;
        if ids_of(&card).iter().any(|id| equal.contains(id)) {
            found = Some((n, card));
            break;
        }
    }
    let (n, card) = found.ok_or("No card has the shared fact")?;
    let (printed, cut): (Vec<EntryNo>, Vec<EntryNo>) =
        equal.iter().partition(|id| ids_of(&card).contains(id));
    record(&mut play, seat(n), card)?;
    let code = play.code(n);
    let before = play.talk.clone();
    let mut vote = |id: &str| {
        let answer = format!("number 40 --because {id}\nIt is long.");
        play.say(&code, &answer)
    };
    let absent = vote("e99999");
    assert_eq!(absent.exit(), 2);
    assert_eq!(cut.len(), 497);
    for id in cut {
        assert!(vote(&id.to_string()) == absent, "{id} has its own refusal");
    }
    assert!(play.talk == before, "A refused answer changed the talk");
    let [a, b, c] = printed.try_into().map_err(|_| "Not three ids")?;
    play.cast(n, &format!("number 40 --because {a},{b},{c}\nIt is long."));
    Ok(())
}

/// In a small talk, each card has all facts, also the ones of its reader.
#[test]
fn an_example_names_an_id_that_the_card_prints() -> TestResult {
    let mut cut = 0;
    for seed in 0..20 {
        let mut play = Play::open_groups(builtin("forecast"), (5, 1), false, seed, &[]);
        for n in 1..=5 {
            play.cast(
                n,
                &format!("fact\n{SHARED}\n---\nfact\n{SHARED}\n---\nfact\n{SHARED}"),
            );
        }
        for n in 1..=5 {
            let card = relay(&play.talk, seat(n))?;
            assert!(card.text.contains(" and 12 more.\n"));
            assert_eq!(card.text.matches(SHARED).count(), 1);
            let example = ids_after(&card.text, "that moved you, for example ");
            assert_eq!(example.len(), 1);
            let ids: Vec<_> = ids_of(&card).iter().map(ToString::to_string).collect();
            assert!(
                ids.contains(&example[0]),
                "{} is not on the card",
                example[0]
            );
        }
        first_numbers(&mut play);
        for n in play.talk.due(MAIN).ok_or("No step")?.seats {
            let card = relay(&play.talk, n)?;
            let ids: Vec<_> = ids_of(&card).iter().map(ToString::to_string).collect();
            let refused = render(
                &play.talk,
                MAIN,
                Viewer::Seat(n),
                Request::RelayReceipt(
                    play.clone()
                        .say(&play.code(n.get()), "objection\nIt is old."),
                ),
            )?;
            for example in [
                ids_after(&card.text, "is one fact, for example "),
                ids_after(&refused.text, "objection --to "),
            ] {
                assert_eq!(example.len(), 1);
                assert!(
                    ids.contains(&example[0]),
                    "{} is not on the card",
                    example[0]
                );
                let mut play = play.clone();
                let card = relay(&play.talk, n)?;
                record(&mut play, n, card)?;
                play.cast(
                    n.get(),
                    &format!("objection --to {}\nIt is old.", example[0]),
                );
                cut += 1;
            }
        }
    }
    assert_eq!(cut, 200);
    Ok(())
}

fn first_numbers(play: &mut Play) {
    for n in 1..=5 {
        play.cast(n, "number 40\nThe road is long.");
    }
}

#[test]
fn a_card_prints_the_equal_facts_that_the_discussion_names() -> TestResult {
    for seed in 0..10 {
        let mut play = Play::open(5, false, seed);
        let ids: Vec<_> = (1..=5)
            .map(|n| play.cast(n, &format!("fact\n{SHARED}")))
            .collect();
        play.pass_due();
        first_vote(&mut play, 5);
        for (n, id) in [(1, ids[3]), (2, ids[4])] {
            let entry = read_entry(&play.talk, n, id)?;
            record(&mut play, seat(n), entry)?;
            let answer = format!("objection --to A --because {id}\nMap {n} is old.");
            play.cast(n, &answer);
        }
        play.pass_due();
        play.pass_due();
        for n in 1..=5 {
            let card = relay(&play.talk, seat(n))?;
            assert!(card.text.contains("FACTS, read first\n"));
            assert!(card.text.contains("\n5 equal facts: "));
            for id in &ids[3..] {
                assert!(ids_of(&card).contains(id), "s{n} does not see {id}");
            }
        }
    }
    Ok(())
}

fn read_entry(talk: &Talk, n: u16, id: EntryNo) -> Result<Output, hall_core::view::ViewError> {
    let request = Request::ReadEntry(ReadEntry { id, word: "seat" });
    render(talk, MAIN, Viewer::Seat(seat(n)), request)
}
