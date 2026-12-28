//! Talks with two or three blind groups. The group of each seat is counted by hand: with two groups
//! s1, s3, s5 are together, with three groups s1, s4, s7.
#![allow(clippy::unwrap_used)]

pub mod support;

use hall_core::entry::{Entry, EntryNo};
use hall_core::format::Format;
use hall_core::talk::{Debt, MAIN, Outcome, Payload, Talk, apply};
use support::{Play, replay, seat};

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

/// What one seat of the second group does in another way.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    Ballot,
    Objection,
    /// The fact that an objection is against. Only a forecast has it.
    Target,
    Answer,
}

/// A talk after each answer. Each seat writes one fact, and one seat of each group objects.
fn story(name: &str, (seats, groups): (u16, u16), change: Option<Change>) -> Vec<Play> {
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
    let fact = |n: u16, own: Change| first[usize::from(n == 2 && change == Some(own))];
    while play.talk.result(MAIN).is_none() {
        let step = play.talk.format().steps()[usize::from(at(&play).0) - 1]
            .name
            .clone();
        let owing = due(&play);
        // The seat with the change is s2, or the seat of its group that can act.
        let second = owing.iter().copied().find(|n| (n - 1) % groups == 1);
        let mut objects: Vec<_> = (0..groups).collect();
        for n in owing {
            let role = if second == Some(n) { 2 } else { 1 };
            play.show(n, first.to_vec());
            let answer = match (step.as_str(), at(&play).1) {
                ("first_vote" | "last_vote", _) => {
                    let because = if step == "first_vote" {
                        fact(role, Change::Ballot)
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
                        let target = fact(role, Change::Target);
                        format!("objection --to {target}\nThe map is old.")
                    } else {
                        let because = fact(role, Change::Objection);
                        format!("objection --to A --because {because}\nThe slope is steep.")
                    }
                }
                (_, 1) => "pass".into(),
                _ => {
                    let because = fact(role, Change::Answer);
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

#[test]
fn the_facts_of_a_group_do_not_depend_on_another_group() {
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
        for (name, change) in changes {
            let one = story(name, (seats, groups), None);
            let two = story(name, (seats, groups), Some(change));
            assert_eq!(one.len(), two.len());
            let mut own = 0;
            for (one, two) in one.iter().zip(&two) {
                let plans = [one, two].map(|play| play.talk.current(MAIN).unwrap().1);
                for group in 1..=groups {
                    let [a, b] = plans.map(|plan| plan.deal(group).unwrap());
                    assert!(a == b || group == 2, "{name} {seats} {change:?}: {group}");
                    own += usize::from(a != b);
                }
            }
            // A ballot stays sealed for its own group too.
            assert_eq!(own > 0, change != Change::Ballot, "{name} {change:?}");
        }
    }
}
