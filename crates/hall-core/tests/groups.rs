//! Talks with two or three blind groups. The group of each seat is counted by hand: with two groups
//! s1, s3, s5 are together, with three groups s1, s4, s7.
#![allow(clippy::unwrap_used)]

pub mod support;

use std::time::Duration;

use hall_core::engine::{Control, Input, Rule, Silent};
use hall_core::entry::{Entry, EntryNo};
use hall_core::format::Format;
use hall_core::talk::{Debt, MAIN, Outcome, Payload, Talk, apply};
use hall_core::text::OptionId;
use hall_core::view::{CliCard, Data, GroupsData, Output, Request, SeatCard, Viewer, render};
use support::{KEY, Play, replay, rid, seat};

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

/// A talk before its last vote. The seats of `quiet` say nothing in the discussion, all others pass.
fn before_last_vote(name: &str, (seats, groups): (u16, u16), ruling: bool, quiet: &[u16]) -> Play {
    let options: &[&str] = match name {
        "forecast" => &[],
        _ => &["North", "South", "East"],
    };
    let format = Format::builtin(name).unwrap();
    let mut play = Play::open_groups(format, (seats, groups), ruling, 1, options);
    play.pass_due();
    if name != "forecast" {
        play.pass_due();
    }
    for n in due(&play) {
        let ballot = match name {
            "forecast" => "number 5",
            _ => "score A=5 B=5 C=5",
        };
        play.cast(n, &format!("{ballot}\nI do not know yet."));
    }
    for n in due(&play) {
        if quiet.contains(&n) {
            silent(&mut play, n);
        } else {
            play.cast(n, "pass");
        }
    }
    play
}

fn silent(play: &mut Play, n: u16) {
    let reply = play.send(Input::Silent(Silent {
        track: MAIN,
        seat: seat(n),
        actor: Control::Terminal,
        at: None,
    }));
    assert_eq!(reply.exit(), 0);
}

fn show(play: &Play, request: Request<'_>) -> Output {
    render(&play.talk, MAIN, Viewer::Person, request).unwrap()
}

/// The short result. The long one has the same words about the groups, on a line of their own.
fn result(play: &Play, groups: &str) -> String {
    replay(&play.talk);
    let long = show(play, Request::ResultDetails(())).text;
    assert!(long.contains(&format!("\n{groups}\n")), "{long}");
    assert!(long.contains(" the hall showed to no member of any group: "));
    let short = show(play, Request::Result(())).text;
    assert!(short.contains(&format!(" {groups}\n")), "{short}");
    assert_eq!(
        short.matches(" group").count(),
        long.matches(" group").count() - 1
    );
    // Eight lines and the next command.
    assert!(short.lines().count() <= 9, "{short}");
    assert!(!format!("{short}{long}").contains("independent"));
    short
}

fn data(play: &Play) -> GroupsData {
    let Some(Data::Result(data)) = show(play, Request::ResultJson(())).data else {
        panic!("No data");
    };
    data.groups.unwrap()
}

/// The ballots, the top and the middle numbers of a group, and if it discussed.
type Line = (usize, String, Option<(u64, u64)>, bool);

fn each(play: &Play) -> Vec<Line> {
    let data = data(play);
    let numbers: Vec<_> = data.each.iter().map(|line| line.group).collect();
    assert_eq!(numbers, (1..=numbers.len() as u16).collect::<Vec<_>>());
    let lines = data.each.into_iter();
    lines
        .map(|line| {
            let top: Vec<_> = line.top.iter().map(ToString::to_string).collect();
            (line.ballots, top.concat(), line.middle, line.discussed)
        })
        .collect()
}

/// Group 1: A 17, B 16, C 4. Group 2: A 15, B 20, C 6. Group 3: A 17, B 17, C 12.
/// Together: A 49, B 53, C 22 of 9 ballots.
const NINE: [&str; 9] = [
    "A=9 B=2 C=1",
    "A=1 B=9 C=4",
    "A=7 B=7 C=1",
    "A=3 B=8 C=2",
    "A=8 B=7 C=2",
    "A=4 B=5 C=9",
    "A=5 B=6 C=1",
    "A=6 B=4 C=0",
    "A=6 B=5 C=2",
];

fn last_vote(play: &mut Play, ballots: &[&str]) {
    for (n, points) in (1..).zip(ballots) {
        play.cast(n, &format!("score {points}\nI walked there."));
    }
}

#[test]
fn the_line_of_the_groups_equals_a_count_by_hand() {
    let mut play = before_last_vote("decision", (9, 3), true, &[]);
    last_vote(&mut play, &NINE);
    let line = "Top of each group: A, B, A and B. The groups differ.";
    let text = result(&play, line);
    let best = "\nBest: B, 5.9 of 10. 4 of 9 seats give no option more points. Then A 5.4, C 2.4. ";
    assert!(text.contains(&format!("{best}{line}\n")), "{text}");
    // Each ballot counts one time.
    assert!(text.starts_with("decision t9m1: NO RULING YET. 9 of 9 seats voted.\n"));
    let expected = ["A", "B", "AB"].map(|top| (3, top.to_owned(), None, true));
    assert_eq!(each(&play), expected);
    assert_eq!(data(&play).differ, Some(true));
    assert!(!data(&play).could_read_each_other);
    // With a ruling the line is still the last part of the count.
    let reply = play.send(Input::Rule(Rule {
        id: rid("rule"),
        track: MAIN,
        actor: Control::Terminal,
        run: 0,
        choice: OptionId::parse("C"),
        reason: "It is flat.",
    }));
    assert_eq!(reply.exit(), 0);
    result(&play, line);
}

#[test]
fn groups_with_one_top_do_not_differ() {
    // Group 1: A 10, B 23, C 12. Group 2: A 12, B 14, C 12.
    let mut play = before_last_vote("cause", (6, 2), false, &[]);
    last_vote(
        &mut play,
        &[
            "A=2 B=6 C=0",
            "A=0 B=1 C=0",
            "A=7 B=8 C=3",
            "A=3 B=4 C=3",
            "A=1 B=9 C=9",
            "A=9 B=9 C=9",
        ],
    );
    result(&play, "Top of each group: B, B.");
    assert_eq!(data(&play).differ, Some(false));

    // A tie in both groups with the same options is one top too.
    let mut play = before_last_vote("decision", (6, 2), false, &[]);
    last_vote(&mut play, &["A=4 B=4 C=1"; 6]);
    result(&play, "Top of each group: A and B, A and B.");
    assert_eq!(data(&play).differ, Some(false));
}

#[test]
fn a_tie_of_many_options_names_five_and_counts_the_rest() {
    let ways = ["North", "South", "East", "West", "Up", "Down", "Out"];
    let format = Format::builtin("decision").unwrap();
    let mut play = Play::open_groups(format, (6, 2), false, 1, &ways);
    play.pass_due();
    play.pass_due();
    let equal = "score A=5 B=5 C=5 D=5 E=5 F=5 G=5\nI do not know.";
    while !due(&play).is_empty() {
        let is_vote = matches!(at(&play).0, 3 | 5);
        for n in due(&play) {
            play.cast(n, if is_vote { equal } else { "pass" });
        }
    }
    let tie = "A and B and C and D and E and 2 more";
    result(&play, &format!("Top of each group: {tie}, {tie}."));
}

#[test]
fn a_silent_group_does_not_stop_the_talk() {
    let mut play = before_last_vote("decision", (9, 3), false, &[2, 5, 8]);
    assert_eq!(at(&play), (5, 1));
    // The vote does not wait for the seats that gave no answer before it.
    for n in [1, 3, 4, 6, 7, 9] {
        play.cast(n, "score A=8 B=2 C=1\nI walked there.");
    }
    assert_eq!(
        play.talk.result(MAIN).unwrap().outcome,
        Some(Outcome::Answered)
    );
    let text = result(
        &play,
        "Top of each group: A, no vote, A. Group 2 did not discuss.",
    );
    assert!(text.starts_with("decision t9m1: ANSWERED. 6 of 9 seats voted.\n"));
    assert_eq!(data(&play).differ, Some(false));
    let full = (3, "A".to_owned(), None, true);
    let quiet = (0, String::new(), None, false);
    assert_eq!(each(&play), [full.clone(), quiet, full]);

    // A group with no word in the discussion can still vote.
    let mut play = before_last_vote("decision", (9, 3), false, &[2, 3, 5, 6, 8, 9]);
    for n in [2, 3, 5, 6, 8, 9, 1, 4, 7] {
        let points = if n % 3 == 2 {
            "A=1 B=2 C=8"
        } else {
            "A=8 B=2 C=1"
        };
        play.cast(n, &format!("score {points}\nI walked there."));
    }
    let line = "Top of each group: A, C, A. The groups differ. Groups 2 and 3 did not discuss.";
    result(&play, line);
}

#[test]
fn a_forecast_shows_the_middle_number_of_each_group_and_no_judgement() {
    // Group 1: 4, 6, 9. Group 2: 3 and 8. Together: 3, 4, 6, 8, 9.
    let mut play = before_last_vote("forecast", (6, 2), false, &[6]);
    for (n, value) in [(1, 4), (2, 3), (3, 9), (4, 8), (5, 6)] {
        play.cast(n, &format!("number {value}\nIt is near."));
    }
    let line = "Middle number of each group: 6, 5.5.";
    let text = result(&play, line);
    assert!(
        text.contains(&format!("\nMiddle number: 6. First vote: 5. {line}\n")),
        "{text}"
    );
    let expected =
        [(3, (6, 6)), (2, (3, 8))].map(|(n, middle)| (n, String::new(), Some(middle), true));
    assert_eq!(each(&play), expected);
    assert_eq!(data(&play).differ, None);
}

#[test]
fn too_few_ballots_give_no_group_a_top() {
    let mut play = before_last_vote("decision", (9, 3), false, &[]);
    play.cast(1, "score A=8 B=2 C=1\nI walked there.");
    play.send_at(Input::Limit(MAIN), 24 * 60 * 60);
    assert_eq!(
        play.talk.result(MAIN).unwrap().outcome,
        Some(Outcome::TooFew)
    );
    for request in [Request::Result(()), Request::ResultDetails(())] {
        let text = show(&play, request).text;
        assert!(!text.contains("each group"), "{text}");
    }
    assert_eq!(each(&play)[0], (1, String::new(), None, true));
    assert_eq!(data(&play).differ, None);
}

#[test]
fn a_restart_after_a_release_says_that_the_groups_could_read_each_other() {
    let line = "Top of each group: A, B, A and B. The groups differ.";
    let read = format!("{line} The groups could read each other before this vote.");
    let start = before_last_vote("decision", (9, 3), true, &[]);

    // The ballots of a vote that starts again before its end stay sealed, and the discussion too.
    let mut sealed = start.clone();
    sealed.cast(1, "score A=8 B=2 C=1\nI walked there.");
    assert_eq!(sealed.order(Some("last_vote")).exit(), 0);
    last_vote(&mut sealed, &NINE);
    result(&sealed, line);
    assert!(!data(&sealed).could_read_each_other);

    // Even a first vote with too few ballots releases the votes.
    let mut early = start.clone();
    assert_eq!(early.order(Some("first_vote")).exit(), 0);
    last_vote(&mut early, &NINE[..1]);
    early.send_at(Input::Limit(MAIN), 24 * 60 * 60);
    assert_eq!(
        early.talk.result(MAIN).unwrap().outcome,
        Some(Outcome::TooFew)
    );
    assert!(!data(&early).could_read_each_other);
    assert_eq!(early.order(None).exit(), 0);
    last_vote(&mut early, &NINE);
    early.pass_due();
    last_vote(&mut early, &NINE);
    result(&early, &read);
    assert!(data(&early).could_read_each_other);

    let mut due = start;
    last_vote(&mut due, &NINE);
    let mut late = due.clone();
    late.send_at(Input::Limit(MAIN), 72 * 60 * 60);
    assert_eq!(
        late.talk.result(MAIN).unwrap().outcome,
        Some(Outcome::NoRuling)
    );
    // An order with no name of a step starts the last vote again.
    for (mut play, from) in [(due.clone(), None), (due, Some("first_vote")), (late, None)] {
        assert_eq!(play.order(from).exit(), 0);
        assert!(play.talk.result(MAIN).is_none());
        if from.is_some() {
            last_vote(&mut play, &NINE);
            play.pass_due();
        }
        last_vote(&mut play, &NINE);
        result(&play, &read);
        assert!(data(&play).could_read_each_other);
    }
}
