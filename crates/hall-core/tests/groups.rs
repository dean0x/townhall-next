//! Talks with two or three blind groups. The group of each seat is counted by hand: with two groups
//! s1, s3, s5 are together, with three groups s1, s4, s7.
#![allow(clippy::unwrap_used)]

pub mod support;

use std::time::Duration;

use hall_core::entry::{Entry, EntryNo};
use hall_core::format::Format;
use hall_core::talk::{Debt, MAIN, Outcome, Payload, Talk, apply};
use hall_core::view::{CliCard, Request, SeatCard, Viewer, render};
use support::{KEY, Play, replay, seat};

const DECISION: &str = include_str!("../formats/decision.toml");

fn open(name: &str, seats: u16, groups: u16) -> Play {
    let options: &[&str] = if name == "forecast" {
        &[]
    } else {
        &["North", "South"]
    };
    let format = Format::builtin(name).unwrap();
    Play::open_groups(format, (seats, groups), false, 1, options)
}

fn at(play: &Play) -> (u16, u16) {
    let place = play.talk.current(MAIN).unwrap().0;
    (place.step, place.lap)
}

fn due(play: &Play) -> Vec<u16> {
    let due = play.talk.due(MAIN).unwrap();
    let mut seats: Vec<_> = due.seats.into_iter().map(|seat| seat.get()).collect();
    seats.sort_unstable();
    seats
}

fn vote(play: &mut Play) {
    for n in due(play) {
        play.cast(n, "score A=8 B=2\nNorth is level.");
    }
}

#[test]
fn an_open_row_with_a_wrong_number_of_groups_is_refused() {
    let play = open("decision", 9, 3);
    let saved = play.talk.entries().next().unwrap();
    for (groups, expected) in [(0, false), (1, true), (3, true), (4, false)] {
        let mut row = saved.row.clone();
        let Payload::Open(roster) = &mut row.data.value else {
            panic!("No open row");
        };
        roster.groups = groups;
        let mut talk = Talk::new(play.talk.id().clone(), play.talk.format().clone());
        let entry = Entry {
            row,
            n: saved.n,
            hash: Some([1; 32]),
            sum: [2; 32],
        };
        let is_ok = apply(&mut talk, entry, saved.body.clone()).is_ok();
        assert_eq!(is_ok, expected, "{groups}");
    }
}

/// The refusal of a wrong answer shows a right first line.
#[test]
fn a_refusal_names_a_fact_from_the_card_of_the_seat() {
    let mut play = open("forecast", 14, 2);
    for n in 1..=14 {
        play.cast(n, &format!("fact\nMap {n} shows a gate."));
    }
    for n in due(&play) {
        play.cast(n, "number 7\nIt is near.");
    }
    for n in due(&play) {
        let reply = play.say(&play.code(n), "objection\nThe map is old.");
        assert_eq!(reply.exit(), 2);
        let out = render(
            &play.talk,
            MAIN,
            Viewer::Seat(seat(n)),
            Request::RelayReceipt(reply),
        );
        let text = out.unwrap().text;
        let (_, id) = text.split_once("objection --to ").unwrap();
        assert!(
            card(&play, n).contains(&format!("\n{id} s")),
            "s{n}: {text}"
        );
    }
}

fn debts(play: &Play) -> Vec<Debt> {
    play.talk.current(MAIN).unwrap().1.debts.clone()
}

#[test]
fn each_group_draws_its_own_panel() {
    // Up to 7 seats of a group discuss, and 5 of a larger one.
    for (seats, groups, panels, starts) in [
        (6, 2, [3, 3, 0], 6 + 6 + 6 + 2 * 6 + 6),
        (14, 2, [7, 7, 0], 14 + 10 + 14 + 2 * 14 + 14),
        (14, 3, [5, 5, 4], 14 + 10 + 14 + 2 * 14 + 14),
        (22, 3, [5, 7, 7], 22 + 10 + 22 + 2 * 19 + 22),
        (50, 3, [5, 5, 5], 50 + 10 + 50 + 2 * 15 + 50),
        (50, 1, [5, 0, 0], 50 + 10 + 50 + 2 * 5 + 50),
    ] {
        let mut play = open("decision", seats, groups);
        assert_eq!(play.talk.extent().unwrap().starts, starts, "{seats}");
        play.pass_due();
        play.pass_due();
        vote(&mut play);
        assert_eq!(at(&play), (4, 1));
        let mut found = [0; 3];
        for n in due(&play) {
            found[usize::from((n - 1) % groups)] += 1;
        }
        assert_eq!(found, panels, "{seats} seats, {groups} groups");
        replay(&play.talk);
    }
}

#[test]
fn a_debt_stays_in_the_group_of_its_writer() {
    for (seats, groups) in [(9, 3), (14, 2), (50, 3)] {
        let mut play = open("decision", seats, groups);
        play.pass_due();
        let author = due(&play)[0];
        play.cast(author, "option\nGo east past the gate.");
        play.pass_due();
        for n in due(&play) {
            play.cast(n, "score A=8 B=2 C=1\nNorth is level.");
        }
        let panel = due(&play);
        let mut writers = Vec::new();
        for &n in &panel {
            writers.push((n, play.cast(n, "objection --to C\nThe gate is narrow.")));
        }
        assert_eq!(at(&play), (4, 2));
        let debts = debts(&play);
        assert_eq!(debts.len(), panel.len());
        let group = |n: u16| (n - 1) % groups;
        for (writer, id) in writers {
            let debt = debts.iter().find(|debt| debt.objection == id).unwrap();
            let owner = debt.seat.get();
            assert!(panel.contains(&owner));
            assert_eq!(group(owner), group(writer), "s{writer} to s{owner}");
            // The author answers only the own group. In each other group the lot decides.
            let is_author = panel.contains(&author) && group(author) == group(writer);
            assert_eq!(owner == author, is_author);
            assert_eq!(debt.lot.is_empty(), is_author);
            assert!(is_author || owner != writer);
        }
        replay(&play.talk);
    }
}

#[test]
fn an_objection_with_no_other_seat_in_its_group_stays_open() {
    let panels = "panel     = 5\nall_up_to = 7";
    assert!(DECISION.contains(panels));
    let format = Format::parse(&DECISION.replace(panels, "panel = 1")).unwrap();
    let mut play = Play::open_groups(format, (6, 2), false, 1, &["North", "South"]);
    play.pass_due();
    play.pass_due();
    vote(&mut play);
    let panel = due(&play);
    assert_eq!(panel.len(), 2);
    let ids: Vec<EntryNo> = panel
        .iter()
        .map(|&n| play.cast(n, "objection --to A\nThe slope is steep."))
        .collect();
    assert_eq!(at(&play), (5, 1));
    assert_eq!(debts(&play), []);
    vote(&mut play);
    let result = play.talk.result(MAIN).unwrap();
    assert_eq!(result.outcome, Some(Outcome::Answered));
    assert_eq!(result.open_objections, ids);
    replay(&play.talk);
}

fn card(play: &Play, n: u16) -> String {
    let request = Request::RelayCard(seat_card(n));
    let card = render(&play.talk, MAIN, Viewer::Seat(seat(n)), request);
    card.unwrap().text
}

#[test]
fn a_card_shows_no_trace_of_a_discussion_in_another_group() {
    let objects = |play: &mut Play, writers: &[u16]| {
        for n in due(play) {
            if writers.contains(&n) {
                play.cast(n, "objection --to A\nThe slope is steep.");
            } else {
                play.cast(n, "pass");
            }
        }
    };
    let mut play = open("decision", 6, 2);
    play.pass_due();
    play.pass_due();
    vote(&mut play);
    for n in due(&play) {
        assert!(
            card(&play, n).contains(&format!("You are seat s{n}, one of 3 seats that discuss."))
        );
    }
    let mut quiet = play.clone();
    objects(&mut quiet, &[]);
    objects(&mut play, &[2, 4]);
    assert_eq!((at(&play), at(&quiet)), ((4, 2), (5, 1)));
    // The seats of the first group have no part in this round, and their card says nothing else.
    for n in [1, 3, 5] {
        let card = card(&play, n);
        for word in ["OBJECTION", "ANSWER", "OWE", "other group", "groups"] {
            assert!(!card.contains(word), "{word} for s{n}");
        }
    }
    let owners = due(&play);
    let other = [2, 4, 6].into_iter().find(|n| !owners.contains(n)).unwrap();
    assert!(card(&play, other).contains("OTHER OBJECTIONS\n"));
    for n in owners {
        let ids: Vec<_> = debts(&play)
            .into_iter()
            .filter(|debt| debt.seat == seat(n))
            .collect();
        let texts: Vec<_> = ids
            .iter()
            .map(|debt| format!("answer --to {}\nThe path has steps.", debt.objection))
            .collect();
        play.cast(n, &texts.join("\n---\n"));
    }
    assert_eq!(at(&play), (5, 1));
    for n in 1..=6 {
        let [one, two] = [&play, &quiet].map(|play| card(play, n));
        assert_eq!(one == two, n % 2 == 1, "s{n}");
        assert!(!two.contains("OBJECTION"));
        assert_eq!(
            one.matches("\nOBJECTION ").count(),
            if n % 2 == 1 { 0 } else { 2 }
        );
    }
}

/// What one seat of a group does in another way.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    Ballot,
    Objection,
    /// The fact that an objection is against. Only a forecast has it.
    Target,
    Answer,
}

/// A talk after each answer. Each seat writes one fact, and one seat of each group objects. Only
/// the first seat of `group`, a number from 0, makes the change.
fn story(name: &str, (seats, groups): (u16, u16), group: u16, change: Option<Change>) -> Vec<Play> {
    let mut play = open(name, seats, groups);
    let mut facts = Vec::new();
    for n in 1..=seats {
        facts.push(play.cast(n, &format!("fact\nMap {n} shows a gate.")));
    }
    if name == "decision" {
        play.pass_due();
    }
    let mut moments = vec![play.clone()];
    let first = [facts[0], facts[seats as usize - 1]];
    let fact = |is_actor: bool, own: Change| first[usize::from(is_actor && change == Some(own))];
    while play.talk.result(MAIN).is_none() {
        let step = play.talk.format().steps()[usize::from(at(&play).0) - 1]
            .name
            .clone();
        let mut owing = due(&play);
        // This group acts last, so its change moves no number of an entry of the others.
        owing.sort_by_key(|n| ((n - 1) % groups == group, *n));
        let actor = owing.iter().copied().find(|n| (n - 1) % groups == group);
        let mut objects: Vec<_> = (0..groups).collect();
        for n in owing {
            let is_actor = actor == Some(n);
            play.show(n, first.to_vec());
            let answer = match (step.as_str(), at(&play).1) {
                ("first_vote" | "last_vote", _) => {
                    let because = if step == "first_vote" {
                        fact(is_actor, Change::Ballot)
                    } else {
                        first[0]
                    };
                    let vote = if name == "forecast" {
                        "number 7"
                    } else {
                        "score A=8 B=2"
                    };
                    format!("{vote} --because {because}\nIt is near.")
                }
                (_, 1) if objects.contains(&((n - 1) % groups)) => {
                    objects.retain(|group| *group != (n - 1) % groups);
                    if name == "forecast" {
                        let target = fact(is_actor, Change::Target);
                        format!("objection --to {target}\nThe map is old.")
                    } else {
                        let because = fact(is_actor, Change::Objection);
                        format!("objection --to A --because {because}\nThe slope is steep.")
                    }
                }
                (_, 1) => "pass".into(),
                _ => {
                    let because = fact(is_actor, Change::Answer);
                    let debts = debts(&play);
                    let debt = debts.iter().find(|debt| debt.seat == seat(n)).unwrap();
                    let to = debt.objection;
                    format!("answer --to {to} --because {because}\nThe path has steps.")
                }
            };
            play.cast(n, &answer);
            moments.push(play.clone());
        }
    }
    replay(&play.talk);
    moments
}

fn seat_card(n: u16) -> SeatCard<'static> {
    SeatCard {
        seat: seat(n),
        key: &KEY,
        wait: false,
        elapsed: Duration::ZERO,
    }
}

/// Each card of a seat, and the history that a call without a word gets.
fn views(play: &Play, n: u16) -> Vec<String> {
    let look = |viewer, request| {
        let out = render(&play.talk, MAIN, viewer, request).unwrap();
        let page = out.page.map(|page| (page.pages, page.act_code, page.shown));
        let pages = page.as_ref().map_or(1, |page| page.0);
        (pages, format!("{}\n{page:?}", out.text))
    };
    let cli = |page| {
        let card = CliCard {
            seat: seat_card(n),
            word: "seat",
            end: "end",
            page,
        };
        look(Viewer::Seat(seat(n)), Request::ReadPage(card))
    };
    let (pages, first) = cli(1);
    let mut views = vec![first];
    views.extend((2..=pages).map(|page| cli(page).1));
    views.push(look(Viewer::Seat(seat(n)), Request::RelayCard(seat_card(n))).1);
    views.push(look(Viewer::Person, Request::Why(None)).1);
    views
}

#[test]
fn the_cards_of_a_group_do_not_depend_on_another_group() {
    let changes = [
        ("decision", Change::Ballot),
        ("decision", Change::Objection),
        ("decision", Change::Answer),
        ("forecast", Change::Ballot),
        ("forecast", Change::Target),
        ("forecast", Change::Answer),
    ];
    // Up to 12 seats each card has all facts, and only their order can change.
    for (seats, groups) in [(9, 3), (14, 2), (16, 3)] {
        for (name, change, group) in changes
            .iter()
            .flat_map(|&(name, change)| [(name, change, 0), (name, change, 1)])
        {
            let one = story(name, (seats, groups), group, None);
            let two = story(name, (seats, groups), group, Some(change));
            assert_eq!(one.len(), two.len());
            let mut own = 0;
            let mut place = None;
            for (one, two) in one.iter().zip(&two) {
                // The cards change most when a step begins.
                let now = one.talk.current(MAIN).unwrap().0;
                if one.talk.result(MAIN).is_some() || place.replace(now) == Some(now) {
                    continue;
                }
                for n in 1..=seats {
                    let is_equal = views(one, n) == views(two, n);
                    let is_apart = (n - 1) % groups != group;
                    assert!(is_equal || !is_apart, "{name} {change:?}: s{n} at {now:?}");
                    own += usize::from(!is_equal);
                }
            }
            // The voter reads its own first vote again. The own group reads each changed text.
            assert!(own > 0, "{name} {change:?}");
        }
    }
}
