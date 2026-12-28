#![allow(clippy::unwrap_used)]

pub mod support;

use std::time::Duration;

use hall_core::check::OpenFault;
use hall_core::engine::{Control, GiveOrder, Input, Open, Refusal, Reply, Rule};
use hall_core::entry::{Door, TalkId};
use hall_core::format::Format;
use hall_core::talk::{MAIN, Shown, Talk};
use hall_core::text::OptionId;
use hall_core::view::{CliCard, Request, SeatCard, Viewer, render};
use support::{KEY, Play, rid, seat};

const OPTIONS: &[&str] = &[
    "North", "South", "East", "West", "Hill", "River", "Bridge", "Tunnel", "Canal", "Field",
    "Wood", "Road", "Gate",
];
const BALLOT: &str = "score A=8 B=3\nNorth is level.";

fn open(seats: u16, width: u16, options: &'static [&'static str]) -> Open<'static> {
    Open {
        id: rid("open"),
        question: "Where does the path go?",
        options,
        seats,
        width,
        ruling: false,
        groups: 1,
        stay: false,
        again: false,
        door: Door::Terminal,
    }
}

fn first(play: &mut Play) {
    play.cast(1, "fact\nThe map shows a gate.");
    play.cast(2, "fact\nThe guide shows a bridge.");
    play.pass_due();
    play.pass_due();
    assert_eq!(play.talk.current(MAIN).unwrap().0.step, 3);
}

fn order(play: &mut Play, number: u32, actor: Control, text: &str) -> Reply {
    play.send(Input::Order(GiveOrder {
        id: rid(&format!("order-{number}")),
        track: MAIN,
        actor,
        text,
        from: None,
        retire: None,
    }))
}

fn refuse(play: &mut Play, expected: Refusal, send: impl FnOnce(&mut Play) -> Reply) {
    let before = play.talk.clone();
    assert_eq!(send(play), expected.into());
    assert!(play.talk == before, "A refused request changed the talk");
}

#[test]
fn a_person_can_restart_after_the_lead_uses_its_restart_for_that_step() {
    let mut play = Play::open(3, false, 1);
    first(&mut play);
    let lead = Control::Lead(Door::Relay);
    assert!(matches!(
        order(&mut play, 1, lead, "Check the map."),
        Reply::Ordered {
            order: 1,
            restart: Some(3),
            ..
        }
    ));
    refuse(&mut play, Refusal::LeadRestart, |p| {
        order(p, 2, lead, "Check the bridge.")
    });
    assert!(matches!(
        order(&mut play, 2, Control::Terminal, "Check the bridge."),
        Reply::Ordered {
            order: 2,
            restart: Some(3),
            ..
        }
    ));
    assert_eq!(play.talk.current(MAIN).unwrap().0.run, 2);

    for n in 1..=3 {
        play.cast(n, BALLOT);
    }
    play.pass_due();
    assert!(matches!(
        order(&mut play, 3, lead, "Check the gate."),
        Reply::Ordered {
            order: 3,
            restart: Some(5),
            ..
        }
    ));
    let (place, _) = play.talk.current(MAIN).unwrap();
    assert_eq!((place.run, place.step), (3, 5));
}

#[test]
fn a_cli_card_fits_twelve_orders_of_eight_lines() {
    let options = (1..=12)
        .map(|n| format!("Use map {n:02}. {}", "North ".repeat(63)))
        .collect::<Vec<_>>();
    let options = options.iter().map(String::as_str).collect::<Vec<_>>();
    let mut play = Play::open_with_options(3, false, 1, &options);
    for n in 1..=12 {
        let text = format!("Use map {n:02} at A.{}", "\nRead the sign.".repeat(7));
        assert!(matches!(
            order(&mut play, n, Control::Terminal, &text),
            Reply::Ordered { order, restart: None, .. } if order == n
        ));
    }
    refuse(&mut play, Refusal::OrdersFull, |p| {
        order(p, 13, Control::Terminal, "Next.")
    });
    for n in 1..=3 {
        play.cast(
            n,
            &format!("fact\nMap {n} has {}.", "a marker and ".repeat(20)),
        );
    }
    assert_eq!(play.talk.current(MAIN).unwrap().0.step, 3);

    let view = |page| {
        let seat = seat(1);
        let card = CliCard {
            seat: SeatCard {
                seat,
                key: &KEY,
                wait: false,
                elapsed: Duration::ZERO,
            },
            word: "card-word",
            end: "endcard",
            page,
        };
        render(
            &play.talk,
            MAIN,
            Viewer::Seat(seat),
            Request::ReadPage(card),
        )
        .unwrap()
    };
    let pages = view(1).page.unwrap().pages;
    for page in 1..=pages {
        let out = view(page);
        assert_eq!(out.exit, 0);
        assert!(out.text.chars().count() <= 6_000, "Page {page}");
        assert_eq!(out.text.contains("hall say "), page == pages);
        if page == 1 || page == pages {
            assert_eq!(out.text.matches("ORDER ").count(), 12);
            assert_eq!(out.text.matches("Read the sign.").count(), 84);
        }
    }
    assert!(pages > 1);
}

#[test]
fn orders_in_force_allow_at_most_1500_printed_characters() {
    let mut play = Play::open(3, false, 1);
    let text = "é".repeat(1493);
    assert!(matches!(
        order(&mut play, 1, Control::Terminal, &text),
        Reply::Ordered { .. }
    ));
    assert!(matches!(
        order(&mut play, 2, Control::Terminal, "A\u{1b}"),
        Reply::Ordered { .. }
    ));
    refuse(&mut play, Refusal::OrdersFull, |p| {
        order(p, 3, Control::Terminal, "B")
    });
}

#[test]
fn open_accepts_only_the_seat_width_and_option_limits() {
    let mut template = Play::open(3, false, 1);
    template.talk = Talk::new(
        TalkId::parse("t9m1").unwrap(),
        Format::builtin("decision").unwrap(),
    );
    let seat_limits = OpenFault::Seats { low: 3, high: 500 };
    let many = OpenFault::ManyOptions { seats: 3, most: 12 };
    for (seats, width, option_count, fault) in [
        (2, 1, 2, seat_limits),
        (501, 1, 2, seat_limits),
        (3, 0, 2, OpenFault::Width),
        (3, 51, 2, OpenFault::Width),
        (3, 1, 13, many),
    ] {
        refuse(&mut template, Refusal::Numbers(fault), |p| {
            p.send(Input::Open(open(seats, width, &OPTIONS[..option_count])))
        });
    }
    for (seats, width) in [(3, 1), (500, 50)] {
        let mut play = template.clone();
        assert!(matches!(
            play.send(Input::Open(open(seats, width, &OPTIONS[..12]))),
            Reply::Saved(_)
        ));
        let roster = play.talk.roster().unwrap();
        assert_eq!(roster.seats.len(), usize::from(seats));
        assert_eq!(roster.width, width);
        let mut second = open(seats, width, &OPTIONS[..12]);
        second.id = rid("second-open");
        refuse(&mut play, Refusal::Open, |p| p.send(Input::Open(second)));
    }
}

#[test]
fn a_family_name_has_one_to_sixty_four_permitted_signs() {
    let mut play = Play::open(3, false, 1);
    let join = |n, family| Input::Join {
        track: MAIN,
        seat: seat(n),
        family: Some(family),
        door: Door::Relay,
    };
    let too_long = "A".repeat(65);
    for bad in ["", "map room", &too_long] {
        refuse(&mut play, Refusal::Form, |p| p.send(join(1, bad)));
    }
    refuse(&mut play, Refusal::NoSeat, |p| p.send(join(4, "A")));
    assert!(matches!(play.send(join(1, "A")), Reply::Joined(_)));
    let longest = "Ab-9_100".repeat(8);
    assert!(matches!(play.send(join(2, &longest)), Reply::Joined(_)));
}

fn shown(play: &mut Play, page: u16, act_card: bool) -> Reply {
    play.send(Input::Shown {
        place: play.talk.current(MAIN).unwrap().0,
        order: play.talk.newest_order(),
        seat: seat(1),
        shown: Shown {
            page,
            ids: vec![],
            act_card,
            version: play.talk.rules(),
        },
        door: Door::Terminal,
    })
}

#[test]
fn reading_pages_cannot_use_the_rows_reserved_for_an_act_or_its_card() {
    let mut play = Play::open(3, false, 1);
    for page in 1..=150 {
        assert!(matches!(shown(&mut play, page, false), Reply::Shown(_)));
    }
    refuse(&mut play, Refusal::Full, |p| shown(p, 151, false));
    // A card leaves room for three facts, the largest answer of this step.
    for page in 151..=197 {
        assert!(matches!(shown(&mut play, page, true), Reply::Shown(_)));
    }
    refuse(&mut play, Refusal::Full, |p| shown(p, 198, true));
}

#[test]
fn an_act_can_fill_the_200th_row_but_not_go_past_it() {
    let mut play = Play::open(3, false, 1);
    for page in 1..=197 {
        assert!(matches!(shown(&mut play, page, true), Reply::Shown(_)));
    }
    let first = "fact\nThe map shows a gate.";
    let three =
        format!("{first}\n---\nfact\nThe guide shows a bridge.\n---\nfact\nThe note shows a road.");
    assert!(matches!(play.say(&play.code(1), &three), Reply::Saved(_)));
    refuse(&mut play, Refusal::Full, |p| shown(p, 198, true));
    refuse(&mut play, Refusal::Full, |p| shown(p, 198, false));
    assert!(matches!(play.say(&play.code(2), first), Reply::Saved(_)));
}

#[test]
fn one_seat_can_save_one_mib_of_text_but_not_one_byte_more() {
    let mut play = Play::open(3, false, 1);
    let source = play
        .talk
        .format()
        .source()
        .replacen("reason = 300", "reason = 65535", 1);
    let format = Format::parse(&source).unwrap();
    play.talk = Talk::new(play.talk.id().clone(), format);
    assert!(matches!(
        play.send(Input::Open(open(3, 5, &OPTIONS[..2]))),
        Reply::Saved(_)
    ));
    first(&mut play);

    // Four reasons of 262,140 bytes leave 16 bytes for seat 3.
    let ballot = format!("score A=8 B=3\n{}", "🌲".repeat(65_535));
    for _ in 0..4 {
        play.cast(3, &ballot);
    }
    let code = play.code(3);
    refuse(&mut play, Refusal::Full, |p| {
        p.say(&code, "score A=3 B=8\nThe path is open.")
    });
    assert!(matches!(
        play.say(&code, "score A=3 B=8\nThe path is open"),
        Reply::Saved(_)
    ));
}

#[test]
fn a_changed_vote_is_refused_after_all_seats_answer() {
    let mut play = Play::open(3, false, 1);
    first(&mut play);
    play.cast(1, BALLOT);
    let changed = play.code(1);
    play.cast(2, BALLOT);
    play.cast(3, BALLOT);
    assert_eq!(play.talk.current(MAIN).unwrap().0.step, 4);
    refuse(&mut play, Refusal::Closed, |p| {
        p.say(&changed, "score A=3 B=8\nSouth is level.")
    });
}

#[test]
fn a_ruling_is_refused_before_the_vote() {
    let mut play = Play::open(3, true, 1);
    refuse(&mut play, Refusal::NoRuling, |p| {
        p.send(Input::Rule(Rule {
            id: rid("rule"),
            track: MAIN,
            actor: Control::Terminal,
            run: 0,
            choice: OptionId::parse("A"),
            reason: "Use the level path.",
        }))
    });
}
