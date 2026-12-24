#![allow(clippy::unwrap_used)]

mod support;

use hall_core::talk::MAIN;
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
