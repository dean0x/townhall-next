#![allow(clippy::unwrap_used)]

pub mod support;

use hall_core::engine::{Control, Input, Refusal, Reply, Rule, Silent, Stop};
use hall_core::entry::{Action, Data, Door, Entry, EntryNo, Row};
use hall_core::format::Format;
use hall_core::talk::{self, MAIN, Order, Outcome, Payload, Shown};
use hall_core::text::OptionId;
use hall_core::view::{Receipt, Request, Viewer, render};
use support::{Play, replay, rid, seat};

const BALLOT: &str = "score A=8 B=3\nNorth is level.";

fn add_facts(play: &mut Play, seats: u16) {
    for n in 1..=seats {
        play.cast(n, &format!("fact\nMap {n} shows a gate."));
    }
}

fn first(seats: u16) -> Play {
    let mut play = Play::open(seats, false, 1);
    add_facts(&mut play, seats);
    play.pass_due();
    play
}

fn reject_answer(play: &mut Play, n: u16, answer: &str) {
    let before = play.talk.clone();
    let head = answer.lines().next().unwrap();
    assert_eq!(play.say(&play.code(n), answer).exit(), 2, "{head}");
    assert!(play.talk == before, "A refused answer changed the talk");
}

#[test]
fn an_act_code_must_match_the_issued_seat_and_tag() {
    let mut play = Play::open(3, false, 1);
    let code = play.code(1);
    let other_seat = code.replacen("-s1-", "-s2-", 1);
    let mut other_tag = code.clone();
    let last = other_tag.pop().unwrap();
    other_tag.push(if last == '0' { '1' } else { '0' });
    let before = play.talk.clone();
    let fact = "fact\nThe map shows a gate.";

    for changed in [other_seat, other_tag] {
        assert_ne!(changed, code);
        assert_eq!(changed.len(), code.len());
        assert_eq!(play.say(&changed, fact), Refusal::Code.into());
        assert!(play.talk == before, "A refused code changed the talk");
    }
    assert!(matches!(play.say(&code, fact), Reply::Saved(_)));
}

#[test]
fn one_first_ballot_does_not_name_a_leader() {
    let mut play = first(3);
    let ballot = play.cast(1, BALLOT);
    play.pass_due();

    let result = play.talk.result(MAIN);
    assert_eq!(result.and_then(|r| r.outcome), Some(Outcome::TooFew));
    let result = result.unwrap();
    let first = result.first.as_ref().unwrap();
    assert_eq!(first.counted, [ballot]);
    assert!(first.top.is_empty());
    assert!(result.last.is_none());
}

#[test]
fn a_last_vote_below_half_does_not_name_a_winner() {
    for n in 3_u16..=50 {
        let mut play = first(n);
        for s in 1..=n {
            play.cast(s, BALLOT);
        }
        play.pass_due();
        let ballots = (1..n.div_ceil(2))
            .map(|s| play.cast(s, BALLOT))
            .collect::<Vec<_>>();
        play.pass_due();

        let result = play.talk.result(MAIN).unwrap();
        assert_eq!(result.outcome, Some(Outcome::TooFew), "{n} seats");
        let last = result.last.as_ref().unwrap();
        assert_eq!(last.counted, ballots, "{n} seats");
        assert!(last.top.is_empty(), "{n} seats");
        let view = render(&play.talk, MAIN, Viewer::Person, Request::ResultJson(())).unwrap();
        assert!(
            !view.text.contains("No last ballot prefers another option."),
            "{n} seats"
        );
    }
}

#[test]
fn a_ballot_needs_one_score_per_option_and_a_reason_within_the_limit() {
    let mut play = first(3);
    for invalid in [
        "score A=11 B=0\nNorth is level.",
        "score A=-1 B=10\nNorth is level.",
        "score A=0 B=10 C=5\nNorth is level.",
        "score A=0 C=10\nNorth is level.",
        "score A=0\nNorth is level.",
        &format!("score A=0 B=10\n{}", "é".repeat(301)),
    ] {
        reject_answer(&mut play, 1, invalid);
    }
    play.cast(1, &format!("score A=0 B=10\n{}", "é".repeat(300)));
}

#[test]
fn an_objection_act_allows_two_texts_of_up_to_300_characters() {
    let mut play = first(3);
    for s in 1..=3 {
        play.cast(s, BALLOT);
    }
    let two = format!(
        "objection --to A\n{}\n---\nobjection --to B\nThe slope is steep.",
        "é".repeat(300)
    );
    let three = format!("{two}\n---\nobjection --to B\nThe gate is narrow.");

    reject_answer(
        &mut play,
        1,
        &format!("objection --to A\n{}", "é".repeat(301)),
    );
    reject_answer(&mut play, 1, &three);
    play.cast(1, &two);
}

#[test]
fn a_ballot_can_name_three_facts_but_not_an_option() {
    let mut play = Play::open(4, false, 1);
    let facts = (1..=4)
        .map(|s| play.cast(s, &format!("fact\nMap {s} shows a gate.")))
        .collect::<Vec<_>>();
    play.pass_due();
    let (_, plan) = play.talk.current(MAIN).unwrap();
    let option = plan.options[0].entry;
    play.show(1, facts.iter().copied().chain([option]).collect());
    let [a, b, c, d] = facts.try_into().unwrap();

    reject_answer(
        &mut play,
        1,
        &format!("score A=8 B=3 --because {a},{b},{c},{d}\nNorth is level."),
    );
    reject_answer(
        &mut play,
        1,
        &format!("score A=8 B=3 --because {option}\nNorth is level."),
    );
    play.cast(
        1,
        &format!("score A=8 B=3 --because {a},{b},{c}\nNorth is level."),
    );
}

#[test]
fn an_act_can_answer_each_objection_once() {
    let mut play = Play::open(3, false, 1);
    add_facts(&mut play, 3);
    play.cast(2, "option\nFollow the river.");
    play.pass_due();
    for s in 1..=3 {
        play.cast(s, "score A=8 B=3 C=4\nNorth is level.");
    }
    let first = play.cast(1, "objection --to C\nThe bank is steep.");
    let second = play.cast(3, "objection --to C\nThe gate is narrow.");
    play.pass_due();
    let answer = format!("answer --to {first}\nThe bank has steps.");

    reject_answer(
        &mut play,
        2,
        &format!("{answer}\n---\nanswer --to {first}\nThe steps have a rail."),
    );
    play.cast(
        2,
        &format!("{answer}\n---\nanswer --to {second}\nThe gate has room for one person."),
    );
}

#[test]
fn only_the_ten_seats_that_can_fill_the_option_list_propose() {
    let mut play = Play::open(50, false, 1);
    add_facts(&mut play, 50);
    let due = play.talk.due(MAIN).unwrap();
    assert_eq!(due.place.step, 2);
    assert_eq!(due.seats.len(), 10);
    let proposals = due
        .seats
        .into_iter()
        .enumerate()
        .map(|(i, s)| play.cast(s.get(), &format!("option\nUse gate {}.", i + 1)))
        .collect::<Vec<_>>();

    let (place, plan) = play.talk.current(MAIN).unwrap();
    assert_eq!(place.step, 3);
    assert_eq!(plan.options.len(), 12);
    for (option, entry) in plan.options[2..].iter().zip(proposals) {
        assert_eq!(option.entry, entry);
    }
}

#[test]
fn twelve_given_options_go_straight_to_the_first_vote() {
    let options = [
        "North", "South", "East", "West", "Hill", "River", "Bridge", "Tunnel", "Canal", "Field",
        "Wood", "Road",
    ];
    let mut play = Play::open_with_options(50, false, 1, &options);
    add_facts(&mut play, 50);

    let (place, plan) = play.talk.current(MAIN).unwrap();
    assert_eq!(place.step, 3);
    assert_eq!(plan.options.len(), 12);
}

/// Save a row that a build saved earlier. No rule for new rows applies to it.
fn save(play: &mut Play, n: u64, ord: u32, action: Action, value: Payload, body: Option<String>) {
    let talk = &play.talk;
    let row = Row {
        talk: talk.id().clone(),
        place: talk.current(MAIN).unwrap().0,
        ord,
        at: play.wall,
        used: talk.time_used(MAIN).unwrap().0,
        door: Door::Relay,
        action,
        data: Data {
            rules: talk.rules(),
            value,
        },
    };
    let entry = Entry {
        n: EntryNo::new(n).unwrap(),
        row,
        hash: body.as_ref().map(|_| [1; 32]),
        sum: [2; 32],
    };
    talk::apply(&mut play.talk, entry, body).unwrap();
}

fn rows(play: &Play) -> usize {
    play.talk.entries().count()
}

/// The rows of each seat. Index 0 has the rows of the hall and of the controls.
fn rows_by_seat(play: &Play, seats: u16) -> Vec<usize> {
    let mut rows = vec![0; usize::from(seats) + 1];
    for entry in play.talk.entries() {
        let n = match &entry.row.action {
            Action::Join(seat) | Action::Shown(seat) => seat.get(),
            Action::Say { key, .. } => key.seat.get(),
            _ => 0,
        };
        rows[usize::from(n)] += 1;
    }
    rows
}

fn page(number: u16, act_card: bool) -> Shown {
    Shown {
        page: number,
        ids: Vec::new(),
        act_card,
        version: 2,
    }
}

fn show(play: &mut Play, n: u16, shown: Shown) -> Reply {
    play.send(Input::Shown {
        place: play.talk.current(MAIN).unwrap().0,
        order: play.talk.newest_order(),
        seat: seat(n),
        shown,
        door: Door::Relay,
    })
}

/// Give the seat this many rows of pages.
fn fill_seat(play: &mut Play, n: u16, most: usize) {
    let used = rows_by_seat(play, n.max(500))[usize::from(n)];
    let first = rows(play) + 1;
    for i in 0..most - used {
        let number = u16::try_from(1_000 + i).unwrap();
        let ord = play.talk.newest_order();
        let value = Payload::Shown(page(number, true));
        save(
            play,
            (first + i) as u64,
            ord,
            Action::Shown(seat(n)),
            value,
            None,
        );
    }
}

/// Give the talk this many rows with orders. Each order takes the place of the one before it.
fn fill_with_orders(play: &mut Play, most: usize) {
    for n in rows(play) + 1..=most {
        let last = play.talk.newest_order();
        let order = Order {
            restart: None,
            retired: (last > 0).then_some(last),
            voided: 0,
            after_release: false,
            lead: false,
        };
        let id = rid(&format!("old-{n}"));
        let text = Some(format!("Look at map {n}."));
        save(
            play,
            n as u64,
            last + 1,
            Action::Order(id),
            Payload::Order(order),
            text,
        );
    }
}

fn stop(play: &mut Play) -> Reply {
    play.send(Input::Stop(Stop {
        id: rid("stop"),
        track: MAIN,
        actor: Control::Terminal,
        reason: Some("The road is closed."),
    }))
}

/// Let the time of each step pass until the talk ends.
fn wait_for_the_end(play: &mut Play) {
    for _ in 0..20 {
        if play.talk.result(MAIN).is_some_and(|r| r.outcome.is_some()) {
            return;
        }
        play.send_at(Input::Limit(MAIN), 100 * 60 * 60);
    }
    panic!("The talk has no end");
}

#[test]
fn a_seat_has_a_part_of_half_the_rows_of_the_talk() {
    for (seats, most, to_read) in [
        (3, 200, 150),
        (50, 200, 150),
        (250, 200, 150),
        (251, 199, 147),
        (500, 100, 75),
    ] {
        let mut play = Play::open_in(
            Format::builtin("decision").unwrap(),
            seats,
            false,
            1,
            &["North", "South"],
        );
        for number in 1..=to_read {
            assert!(matches!(
                show(&mut play, 1, page(number, false)),
                Reply::Shown(_)
            ));
        }
        assert_eq!(show(&mut play, 1, page(500, false)), Refusal::Full.into());
        for number in to_read + 1..=most - 3 {
            assert!(matches!(
                show(&mut play, 1, page(number, true)),
                Reply::Shown(_)
            ));
        }
        assert_eq!(show(&mut play, 1, page(500, true)), Refusal::Full.into());
        let code = play.code(1);
        fill_seat(&mut play, 1, usize::from(most - 1));
        let two = "fact\nThe map shows a gate.\n---\nfact\nThe gate is open.";
        assert_eq!(play.say(&code, two), Refusal::Full.into(), "{seats} seats");
        let last = play.say(&code, "fact\nThe map shows a gate.");
        assert!(matches!(last, Reply::Saved(_)), "{seats} seats");
        assert_eq!(show(&mut play, 1, page(500, true)), Refusal::Full.into());
        let join = |n| Input::Join {
            track: MAIN,
            seat: seat(n),
            family: None,
            door: Door::Relay,
        };
        assert_eq!(play.send(join(1)), Refusal::Full.into());
        assert_eq!(rows_by_seat(&play, seats)[1], usize::from(most));
        // A repeat of an earlier join needs no row.
        fill_seat(&mut play, 3, usize::from(most - 1));
        let joined = play.send(join(3));
        assert!(matches!(joined, Reply::Joined(_)));
        assert_eq!(play.send(join(3)), joined);
        assert_eq!(rows_by_seat(&play, seats)[3], usize::from(most));
        // The other seats keep their own rows.
        play.cast(2, "fact\nThe gate is open.");
    }
}

#[test]
fn a_card_keeps_room_for_three_facts_at_500_seats() {
    let mut play = Play::open(500, false, 1);
    let refusal = |play: &Play| play.talk.refuse_page(MAIN, seat(1));
    fill_seat(&mut play, 1, 96);
    assert_eq!(refusal(&play), None);
    assert!(matches!(show(&mut play, 1, page(1, true)), Reply::Shown(_)));
    assert_eq!(refusal(&play), None);
    assert_eq!(show(&mut play, 1, page(2, true)), Refusal::Full.into());
    fill_seat(&mut play, 1, 98);
    assert_eq!(refusal(&play), Some(Refusal::Full));
    assert_eq!(show(&mut play, 1, page(1, true)), Refusal::Full.into());
    assert!(matches!(play.order(None), Reply::Ordered { .. }));
    assert_eq!(refusal(&play), Some(Refusal::Full));
    assert_eq!(play.talk.refuse_page(MAIN, seat(2)), None);
}

/// Each seat of a talk in the first vote is at its limit, and one of them did not vote.
fn all_full(seats: u16, groups: u16, most: usize) -> Play {
    let options = ["North", "South"];
    let format = Format::builtin("decision").unwrap();
    let mut play = Play::open_groups(format, (seats, groups), true, 1, &options);
    for n in 1..=seats {
        play.cast(n, &format!("fact\nMap {n} shows a gate.\n---\nfact\nMap {n} shows a pond.\n---\nfact\nMap {n} shows a hill."));
    }
    play.pass_due();
    for n in 1..seats {
        play.cast(n, BALLOT);
    }
    let used = rows_by_seat(&play, seats);
    let mut next = rows(&play) as u64;
    for n in 1..=seats {
        for i in used[usize::from(n)]..most {
            next += 1;
            let value = Payload::Shown(page(u16::try_from(1_000 + i).unwrap(), true));
            save(&mut play, next, 0, Action::Shown(seat(n)), value, None);
        }
    }
    play
}

#[test]
fn full_seats_block_no_close_no_order_and_no_stop() {
    for (seats, groups, most) in [(50, 1, 200), (500, 1, 100), (500, 3, 100)] {
        let mut play = all_full(seats, groups, most);
        let saved = rows_by_seat(&play, seats);
        assert!(saved[1..].iter().all(|n| *n == most), "{seats} seats");
        let code = play.code(seats);
        assert_eq!(play.say(&code, BALLOT), Refusal::Full.into());
        assert_eq!(show(&mut play, seats, page(1, true)), Refusal::Full.into());
        assert_eq!(play.talk.current(MAIN).unwrap().0.step, 3);

        let mut stopped = play.clone();
        assert!(matches!(stop(&mut stopped), Reply::Saved(_)));
        let outcome = |play: &Play| play.talk.result(MAIN).unwrap().outcome;
        assert_eq!(outcome(&stopped), Some(Outcome::Stopped));

        let mut again = play.clone();
        assert!(matches!(
            again.order(None),
            Reply::Ordered {
                restart: Some(3),
                ..
            }
        ));
        let from_facts = again.order(Some("facts"));
        assert!(matches!(
            from_facts,
            Reply::Ordered {
                restart: Some(1),
                ..
            }
        ));
        assert!(matches!(stop(&mut again), Reply::Saved(_)));
        replay(&again.talk);

        // The first vote, the discussion and the last vote close by time.
        wait_for_the_end(&mut play);
        assert_eq!(outcome(&play), Some(Outcome::TooFew));
        assert_eq!(play.talk.current(MAIN).unwrap().0.step, 5);
        assert!(matches!(
            play.order(None),
            Reply::Ordered {
                restart: Some(5),
                ..
            }
        ));
        wait_for_the_end(&mut play);
        assert_eq!(rows_by_seat(&play, seats)[1..], saved[1..]);
        replay(&play.talk);
    }
}

#[test]
fn a_talk_at_its_last_rows_takes_only_closes_rulings_and_stops() {
    let mut play = Play::open(3, true, 1);
    add_facts(&mut play, 3);
    play.pass_due();
    for _ in 0..2 {
        for n in 1..=3 {
            play.cast(n, BALLOT);
        }
        play.pass_due();
    }
    // The clone waits for a ruling, and the talk starts again.
    let mut ruling = play.clone();
    assert!(matches!(play.order(Some("facts")), Reply::Ordered { .. }));
    fill_with_orders(&mut play, 99_899);
    assert_eq!(
        play.talk.refuse_page(MAIN, seat(1)),
        Some(Refusal::TalkFull)
    );
    assert!(matches!(play.order(None), Reply::Ordered { .. }));
    assert_eq!(rows(&play), 99_900);

    let before = play.talk.clone();
    let full: Reply = Refusal::TalkFull.into();
    let code = play.code(1);
    assert_eq!(play.say(&code, "fact\nThe gate is open."), full);
    assert_eq!(show(&mut play, 1, page(1, true)), full);
    assert_eq!(
        play.talk.refuse_page(MAIN, seat(1)),
        Some(Refusal::TalkFull)
    );
    assert_eq!(play.order(None), full);
    let silent = Silent {
        track: MAIN,
        seat: seat(1),
        actor: Control::Terminal,
        at: None,
    };
    assert_eq!(play.send(Input::Silent(silent)), full);
    let join = Input::Join {
        track: MAIN,
        seat: seat(1),
        family: None,
        door: Door::Relay,
    };
    assert_eq!(play.send(join), full);
    assert!(play.talk == before, "A refused act changed the talk");

    let mut stopped = play.clone();
    assert!(matches!(stop(&mut stopped), Reply::Saved(_)));
    wait_for_the_end(&mut play);
    replay(&play.talk);

    fill_with_orders(&mut ruling, 99_900);
    assert_eq!(ruling.order(Some("facts")), full);
    let run = ruling.talk.run(MAIN).unwrap();
    let rule = Rule {
        id: rid("rule"),
        track: MAIN,
        actor: Control::Terminal,
        run,
        choice: OptionId::parse("A"),
        reason: "North is level.",
    };
    assert!(matches!(ruling.send(Input::Rule(rule)), Reply::Saved(_)));
    for play in [&stopped, &play, &ruling] {
        assert!(rows(play) <= 100_000);
        assert!(play.talk.result(MAIN).unwrap().outcome.is_some());
    }
}

/// The last 100 rows are enough for a start and a close of each round, for a ruling and a stop.
#[test]
fn each_format_ends_in_the_last_rows() {
    for name in Format::names() {
        let format = Format::builtin(name).unwrap();
        let rounds = format.steps().len() * usize::from(format.laps());
        assert!(2 * rounds + 10 <= 100, "{name} has {rounds} rounds");
    }
}

#[test]
fn a_saved_talk_with_more_rows_for_a_seat_replays_and_goes_on() {
    let mut play = Play::open_in(
        Format::builtin("decision").unwrap(),
        500,
        false,
        1,
        &["North", "South"],
    );
    fill_seat(&mut play, 1, 180);
    replay(&play.talk);
    let code = play.code(1);
    assert_eq!(
        play.say(&code, "fact\nThe gate is open."),
        Refusal::Full.into()
    );
    play.cast(2, "fact\nThe gate is open.");
    assert!(matches!(play.order(None), Reply::Ordered { .. }));
    assert!(matches!(stop(&mut play), Reply::Saved(_)));
    replay(&play.talk);
}

#[test]
fn a_refusal_of_a_full_talk_names_a_next_step() {
    let mut play = Play::open(3, false, 1);
    let text = |play: &Play, word| {
        let receipt = Receipt {
            reply: Refusal::TalkFull.into(),
            word,
            submitted_pass: false,
        };
        let out = render(&play.talk, MAIN, Viewer::Lead, Request::Receipt(receipt)).unwrap();
        assert_eq!(out.exit, 5);
        out.text
    };
    let full = "Not saved. The talk has reached its limit.\n";
    assert_eq!(text(&play, Some("word")), format!("{full}Stop here.\n"));
    assert_eq!(text(&play, None), format!("{full}Run hall stop t9m1.\n"));
    assert!(matches!(stop(&mut play), Reply::Saved(_)));
    assert_eq!(text(&play, None), format!("{full}Run hall result t9m1.\n"));
}
