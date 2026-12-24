#![allow(clippy::unwrap_used)]

mod support;

use hall_core::engine::{Input, Planned};
use hall_core::entry::{Action, Arrival, Door, Draft, Entry, EntryNo, PartKey, TrackId};
use hall_core::talk::{Act, ApplyError, MAIN, Outcome, Payload, Talk, apply};
use hall_core::view::{Request, Viewer, render};
use support::{Play, replay};

fn first(seats: u16, ruling: bool) -> Play {
    let mut play = Play::open(seats, ruling, 1);
    for n in 1..=seats {
        play.cast(n, &format!("fact\nSource {n} has a map."));
    }
    play.pass_due();
    play
}

fn why(play: &Play) -> String {
    render(&play.talk, MAIN, Viewer::Person, Request::Why(None))
        .unwrap()
        .text
}

#[test]
fn why_compares_counted_top_sets_after_both_tallies() {
    let mut play = first(4, false);
    play.cast(1, "score A=9 B=4\nNorth is near.");
    let old = play.cast(1, "score A=8 B=8\nBoth are near.");
    play.cast(2, "score A=1 B=8\nSouth is near.");
    play.cast(3, "score A=8 B=4\nNorth is open.");
    play.cast(4, "pass");
    play.pass_due();
    let new = play.cast(1, "score A=10 B=8\nNorth is nearer.");
    assert!(!why(&play).contains("top options"));
    play.cast(2, "score A=2 B=9\nSouth is nearer.");
    play.cast(3, "pass");
    play.cast(4, "score A=2 B=9\nSouth is open.");

    let text = why(&play);
    let expected = format!("s1 changed top options: A, B ({old}) to A ({new}).");
    assert!(text.contains(&expected), "Counted top sets did not appear");
    assert!(text.find("Last vote:") < text.find(&expected));
    assert_eq!(text.matches("changed top options:").count(), 1);
    replay(&play.talk);
}

#[test]
fn why_reports_no_changes_only_if_both_votes_count() {
    for restart in [false, true] {
        let mut play = first(3, false);
        play.cast(1, "score A=9 B=4\nNorth is near.");
        play.cast(2, "score A=9 B=4\nNorth is open.");
        play.cast(3, "pass");
        play.pass_due();
        if restart {
            assert_eq!(play.order(None).exit(), 0);
        }
        for n in 1..=3 {
            play.cast(n, "score A=8 B=4\nNorth is still open.");
        }
        let text = why(&play);
        assert_eq!(text.contains("No seat changed its top options."), !restart);
        assert!(!text.contains("changed top options:"));
        replay(&play.talk);
    }
}

#[test]
fn saved_tracks_and_slots_keep_distinct_acts_and_closes() {
    const OTHER: TrackId = TrackId { panel: 1, grp: 2 };
    let mut play = Play::open(3, false, 2);
    let mut start = play.talk.entries().last().unwrap().row.clone();
    assert!(matches!(start.data.value, Payload::Start(_)));
    start.place.track = OTHER;
    let start_id = EntryNo::new(5).unwrap();
    let before = play.talk.clone();
    let mut wrong_start = start.clone();
    wrong_start.place.step = 2;
    let wrong = Planned {
        n: start_id,
        draft: Draft {
            row: wrong_start,
            body: None,
        },
    };
    assert_eq!(wrong.apply(&mut play.talk), Err(ApplyError::Row));
    assert!(play.talk == before, "A noninitial start created a track");
    let start = Planned {
        n: start_id,
        draft: Draft {
            row: start,
            body: None,
        },
    };
    assert_eq!(
        start.apply(&mut play.talk),
        Ok(()),
        "The second track could not start"
    );
    let fact = play.cast(1, "fact\nA north map.");
    let mut row = play.talk.entry(fact).unwrap().row.clone();
    row.place.track = OTHER;
    let mut acts = Vec::new();
    for (n, slot) in [(1, ""), (1, "south"), (2, "")] {
        row.action = Action::Say {
            key: PartKey {
                seat: support::seat(n),
                slot: slot.into(),
                rev: 0,
                part: 0,
            },
            kind: "fact".into(),
            arrival: Arrival::OnTime,
        };
        row.data.value = Payload::Say(Act::Text {
            target: None,
            because: vec![],
        });
        row.door = Door::Relay;
        let id = EntryNo::new(u64::try_from(play.talk.entries().count()).unwrap() + 1).unwrap();
        let draft = Draft {
            row: row.clone(),
            body: Some(format!("Source {id} has its map.")),
        };
        Planned { n: id, draft }.apply(&mut play.talk).unwrap();
        acts.push(id);
    }
    let main = play.talk.current(MAIN).unwrap().0;
    let other = play.talk.current(OTHER).unwrap().0;
    assert_ne!(main, other);
    let main_key = play.talk.entry(fact).unwrap().row.act_key();
    assert!(main_key != play.talk.entry(acts[0]).unwrap().row.act_key());
    assert!(
        play.talk.entry(acts[0]).unwrap().row.act_key()
            != play.talk.entry(acts[1]).unwrap().row.act_key()
    );
    play.send_at(Input::Limit(OTHER), 900);
    assert_eq!(play.talk.close_for(other).unwrap().counted, acts);
    assert!(play.talk.close_for(main).is_none());
    play.send_at(Input::Limit(MAIN), 900);
    assert_eq!(play.talk.close_for(main).unwrap().counted, [fact]);
    assert_eq!(
        play.talk.result(MAIN).unwrap().outcome,
        Some(Outcome::TooFew)
    );
    assert_eq!(play.talk.current(OTHER).unwrap().0.step, 2);
    play.send_at(Input::Limit(OTHER), 900);
    play.send_at(Input::Limit(OTHER), 600);
    assert_eq!(
        play.talk.result(OTHER).unwrap().outcome,
        Some(Outcome::TooFew)
    );
    replay(&play.talk);
}

#[test]
fn replay_refuses_an_unknown_rules_number_without_a_change() {
    let play = Play::open(3, false, 3);
    let mut target = Talk::new(play.talk.id().clone(), play.talk.format().clone());
    let before = target.clone();
    let open = play.talk.entries().next().unwrap();
    let mut row = open.row.clone();
    row.data.rules = 0;
    let entry = Entry {
        row,
        n: open.n,
        hash: Some([1; 32]),
        sum: [2; 32],
    };
    assert_eq!(
        apply(&mut target, entry, open.body.clone()),
        Err(ApplyError::Rules)
    );
    assert!(target == before, "An old rules number changed the state");
    replay(&play.talk);
}
