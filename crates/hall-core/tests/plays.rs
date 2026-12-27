#![allow(clippy::unwrap_used)]

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use hall_core::engine::{Control, Input, Open, Planned, Refusal, Reply, Rule, Say};
use hall_core::entry::{
    Action, Arrival, Data as Saved, Door, Draft, Entry, EntryNo, PartKey, Place, SeatId, TrackId,
};
use hall_core::format::Format;
use hall_core::talk::{Act, ApplyError, MAIN, Outcome, Payload, Talk, apply};
use hall_core::text::{AnswerError, AnswerInput, Fault, OptionId};
use hall_core::view::{CliCard, Data, Output, ReadEntry, Request, SeatCard, Viewer, render};
use support::{KEY, Play, replay, rid, seat};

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
    assert!(text.find("Last vote").unwrap() < text.find(&expected).unwrap());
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
fn replay_refuses_a_row_with_another_rules_number_without_a_change() {
    for (number, other) in [(1, 0), (1, 2), (2, 1), (2, 3)] {
        let play = under_rules(number);
        let format = play.talk.format().clone();
        let mut target = Talk::saved(play.talk.id().clone(), format, number).unwrap();
        let before = target.clone();
        let open = play.talk.entries().next().unwrap();
        let mut row = open.row.clone();
        row.data.rules = other;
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
        assert!(target == before, "A row with {other} changed the state");
    }
}

/// An open talk with a saved rules number.
fn under_rules(number: u32) -> Play {
    let mut play = Play::open(3, false, 3);
    let format = play.talk.format().clone();
    play.talk = Talk::saved(play.talk.id().clone(), format, number).unwrap();
    let reply = play.send(Input::Open(Open {
        id: rid("open"),
        question: "Where does the path go?",
        options: &["North", "South"],
        seats: 3,
        width: 3,
        ruling: false,
        stay: false,
        again: false,
        door: Door::Terminal,
    }));
    assert_eq!(reply.exit(), 0);
    play
}

#[test]
fn a_talk_keeps_its_rules_number_in_each_row_and_page() {
    for number in [1, 2] {
        let mut play = under_rules(number);
        let question = Request::ReadEntry(ReadEntry {
            id: play.talk.question().unwrap(),
            word: "seat",
        });
        let entry = render(&play.talk, MAIN, Viewer::Seat(seat(1)), question).unwrap();
        for page in [entry.page, relay(&play, seat(2), Duration::ZERO).page] {
            assert_eq!(page.unwrap().shown.version, number);
        }
        play.show(2, vec![]);
        for (step, lap) in [(1, 1), (2, 1), (3, 1), (4, 1), (4, 2), (5, 1)] {
            advance(&mut play, step, lap);
        }
        end(&play, Outcome::Answered);
        let mut rows = play.talk.entries();
        assert!(rows.all(|row| row.row.data.rules == number));
    }
}

#[test]
fn a_new_talk_has_rules_number_2() {
    let play = Play::open(3, false, 3);
    let mut rows = play.talk.entries();
    assert!(rows.all(|row| row.row.data.rules == 2));
}

#[test]
fn an_open_row_with_an_unknown_field_is_refused() {
    let row = format!(
        "rules = 2\n[value.Open]\nseats = [1, 2, 3]\nwidth = 3\nruling = false\nstay = false\n\
        run_limit = {{ secs = 60, nanos = 0 }}\nformat_sum = {:?}\n",
        [0; 32]
    );
    assert!(toml::from_str::<Saved<Payload>>(&row).is_ok());
    let error = toml::from_str::<Saved<Payload>>(&format!("{row}groups = 2\n"));
    assert!(error.unwrap_err().message().contains("`groups`"));
}

#[test]
fn a_talk_with_an_unknown_rules_number_does_not_begin() {
    let play = Play::open(3, false, 3);
    for number in [0, 3, u32::MAX] {
        let format = play.talk.format().clone();
        let talk = Talk::saved(play.talk.id().clone(), format, number);
        assert_eq!(talk.err(), Some(ApplyError::Rules), "{number}");
    }
}

const NORTH: &str = "score A=8 B=3\nNorth is level.";

fn place(play: &Play) -> Place {
    play.talk.current(MAIN).unwrap().0
}

fn lapse(play: &mut Play, step: u16) {
    let (place, plan) = play.talk.current(MAIN).unwrap();
    if place.step == step && play.talk.result(MAIN).is_none_or(|r| r.outcome.is_none()) {
        play.send_at(Input::Limit(MAIN), plan.limit.as_secs());
    }
}

fn ballots(play: &mut Play, voters: u16, answer: &str) -> Vec<EntryNo> {
    let holding = play.talk.due(MAIN).unwrap().holding;
    let mut seats: Vec<_> = (1..=voters).collect();
    // Let seats that do not hold the step act before it can close.
    seats.sort_by_key(|&n| holding.contains(&seat(n)));
    seats.into_iter().map(|s| play.cast(s, answer)).collect()
}

fn end(play: &Play, outcome: Outcome) {
    assert_eq!(play.talk.result(MAIN).unwrap().outcome, Some(outcome));
    replay(&play.talk);
}

fn rule(play: &mut Play, run: u32, choice: &str) -> Reply {
    play.send(Input::Rule(Rule {
        id: rid("pick"),
        track: MAIN,
        actor: Control::Terminal,
        run,
        choice: OptionId::parse(choice),
        reason: "Use the route on public land.",
    }))
}

#[test]
fn late_rulings_and_orders_for_the_wrong_step_do_not_change_the_talk() {
    let mut play = first(3, true);
    assert_eq!(play.order(Some("last_vote")), Refusal::OrderStep.into());
    ballots(&mut play, 3, NORTH);
    play.pass_due();
    let used = play.code(1);
    let receipt = play.say(&used, NORTH);
    let unused = play.code(1);
    play.cast(2, NORTH);
    play.cast(3, NORTH);
    assert_eq!(play.order(Some("ruling")), Refusal::OrderStep.into());
    assert!(matches!(
        play.order(None),
        Reply::Ordered {
            restart: Some(5),
            voided: 3,
            ..
        }
    ));
    let before = play.talk.clone();
    assert_eq!(
        rule(&mut play, 0, "A"),
        Refusal::WrongRun { current: 1 }.into()
    );
    assert_eq!(play.say(&unused, NORTH).exit(), 4);
    assert_eq!(play.say(&used, "pass"), receipt);
    assert!(play.talk == before, "A stale request changed the talk");
    assert_eq!(play.talk.due(MAIN).unwrap().seats.len(), 3);
    let current = ballots(&mut play, 3, NORTH);
    assert_eq!(rule(&mut play, 1, "B").exit(), 0);
    assert_eq!(
        play.talk
            .result(MAIN)
            .unwrap()
            .last
            .as_ref()
            .unwrap()
            .counted,
        current
    );
    assert_eq!(play.order(None), Refusal::Ended(Outcome::Ruled).into());
    end(&play, Outcome::Ruled);
}

#[test]
fn silence_and_pass_end_without_a_winner_at_every_size() {
    for n in 3..=50 {
        let mut silent = Play::open(n, false, 1);
        lapse(&mut silent, 1);
        end(&silent, Outcome::TooFew);

        let mut pass = Play::open(n, false, 1);
        for step in 1..=3 {
            assert_eq!(place(&pass).step, step);
            pass.pass_due();
        }
        assert!(
            pass.talk
                .result(MAIN)
                .unwrap()
                .first
                .as_ref()
                .unwrap()
                .counted
                .is_empty()
        );
        end(&pass, Outcome::TooFew);
    }
}

#[test]
fn minimum_half_and_full_attendance_count_only_the_ballots_cast() {
    for n in 3_u16..=50 {
        let half = n.div_ceil(2);
        for (facts, first_voters, last_voters) in [(2, 2, half), (n, half, half), (n, n, n)] {
            let mut play = Play::open(n, false, 1);
            for s in 1..=facts {
                play.cast(s, &format!("fact\nSource {s} has a map."));
            }
            lapse(&mut play, 1);
            lapse(&mut play, 2);
            let first = ballots(&mut play, first_voters, NORTH);
            lapse(&mut play, 3);
            lapse(&mut play, 4);
            assert_eq!(place(&play).step, 5);
            let last = ballots(&mut play, last_voters, NORTH);
            lapse(&mut play, 5);
            let result = play.talk.result(MAIN).unwrap();
            assert_eq!(
                result.first.as_ref().unwrap().counted,
                first,
                "First vote at {n} seats"
            );
            assert_eq!(
                result.last.as_ref().unwrap().counted,
                last,
                "Last vote at {n} seats"
            );
            end(&play, Outcome::Answered);
        }
    }
}

fn advance(play: &mut Play, step: u16, lap: u16) {
    match (step, lap) {
        (1, 1) => {
            for n in 1..=3 {
                play.cast(n, &format!("fact\nMap from station {n}."));
            }
        }
        (4, 1) => {
            play.cast(1, "objection --to A\nThe bridge is narrow.");
            play.pass_due();
        }
        (2, 1) | (4, 2) => play.pass_due(),
        (3 | 5, 1) => {
            ballots(play, 3, NORTH);
        }
        (6, 1) => lapse(play, 6),
        _ => panic!("Unexpected step {step}.{lap}"),
    }
}

#[test]
fn an_order_in_each_step_starts_only_the_expected_vote_again() {
    let mut baseline = Play::open(3, true, 1);
    for (step, lap, restart) in [
        (1, 1, None),
        (2, 1, None),
        (3, 1, Some(3)),
        (4, 1, Some(3)),
        (4, 2, Some(3)),
        (5, 1, Some(5)),
        (6, 1, Some(5)),
    ] {
        assert_eq!((place(&baseline).step, place(&baseline).lap), (step, lap));
        let mut play = baseline.clone();
        let Reply::Ordered {
            restart: actual, ..
        } = play.order(None)
        else {
            panic!("Order not saved")
        };
        assert_eq!(actual, restart);
        assert_eq!(place(&play).step, restart.unwrap_or(step));
        for _ in 0..7 {
            if play.talk.result(MAIN).is_some_and(|r| r.outcome.is_some()) {
                break;
            }
            let p = place(&play);
            advance(&mut play, p.step, p.lap);
        }
        end(&play, Outcome::NoRuling);
        advance(&mut baseline, step, lap);
    }
    end(&baseline, Outcome::NoRuling);
}

fn relay(play: &Play, viewer: SeatId, elapsed: Duration) -> Output {
    render(
        &play.talk,
        MAIN,
        Viewer::Seat(viewer),
        Request::RelayCard(SeatCard {
            seat: viewer,
            key: &KEY,
            wait: false,
            elapsed,
        }),
    )
    .unwrap()
}

#[test]
fn a_relay_card_says_if_the_seat_still_owes_an_answer() {
    let mut play = first(3, false);
    let card = |play: &Play| {
        let page = relay(play, seat(1), Duration::ZERO).page.unwrap();
        (page.act_code.is_some(), page.due)
    };
    assert_eq!(card(&play), (true, Some(true)));
    for answer in [NORTH, "pass"] {
        play.cast(1, answer);
        // The seat can vote again, but nobody waits for it.
        assert_eq!(card(&play), (true, Some(false)), "{answer}");
    }
    // An order in a vote asks each seat again.
    assert_eq!(play.order(None).exit(), 0);
    assert_eq!(card(&play), (true, Some(true)));
    // Another view of the same card has no such value.
    let cli = CliCard {
        seat: SeatCard {
            seat: seat(1),
            key: &KEY,
            wait: false,
            elapsed: Duration::ZERO,
        },
        word: "seat",
        end: "end",
        page: 1,
    };
    let viewer = Viewer::Seat(seat(1));
    let cli = render(&play.talk, MAIN, viewer, Request::CliCard(cli)).unwrap();
    assert_eq!(cli.page.unwrap().due, None);
}

#[test]
fn sleep_uses_no_time_and_a_restart_restores_logged_awake_time() {
    let mut play = Play::open(3, false, 1);
    let code = play.code(1);
    play.wall += 300;
    assert_eq!(
        play.send_at(
            Input::Say(Say {
                code: &code,
                answer: AnswerInput::Relay("fact\nA map is on the wall."),
                door: Door::Relay,
            }),
            300
        )
        .exit(),
        0
    );
    play.wall += 8 * 60 * 60;
    play.send(Input::Limit(MAIN));
    assert!(
        relay(&play, seat(2), Duration::ZERO)
            .text
            .contains("ends in 10 min")
    );
    assert!(
        relay(&play, seat(2), Duration::from_secs(120))
            .text
            .contains("ends in 8 min")
    );
    play.wall += 120;
    play.talk = replay(&play.talk);
    assert!(
        relay(&play, seat(2), Duration::ZERO)
            .text
            .contains("ends in 10 min")
    );
    play.send_at(Input::Limit(MAIN), 599);
    assert!(play.talk.result(MAIN).is_none());
    play.send_at(Input::Limit(MAIN), 600);
    end(&play, Outcome::TooFew);
}

fn check_offers(
    play: &Play,
    facts: &BTreeMap<EntryNo, SeatId>,
    seats: u16,
    named: &[EntryNo],
    seed: u16,
) {
    for s in play.talk.due(MAIN).unwrap().seats {
        let card = play.talk.card(MAIN, s, &KEY, false).unwrap();
        let ids: BTreeSet<_> = card.facts.iter().copied().collect();
        let allowed =
            |&id: &EntryNo, &owner: &SeatId| seats <= 12 || owner != s || named.contains(&id);
        let available = facts
            .iter()
            .filter(|&(id, owner)| allowed(id, owner))
            .count();
        assert_eq!(ids.len(), card.facts.len(), "Repeated fact at seed {seed}");
        assert_eq!(ids.len(), available.min(36), "Offer size at seed {seed}");
        assert!(
            ids.iter()
                .all(|id| facts.get(id).is_some_and(|owner| allowed(id, owner))),
            "Wrong fact at seed {seed}"
        );
        assert!(
            named.iter().all(|id| ids.contains(id)),
            "Named fact missing at seed {seed}"
        );
    }
}

fn deal_play(seed: u16) {
    let seats = 3 + seed % 48;
    let mut play = Play::open(seats, false, seed);
    let mut facts = BTreeMap::new();
    for n in 1..=seats {
        let count = if (seed / 48).is_multiple_of(2) {
            3
        } else {
            1 + (seed + n) % 3
        };
        let text = (1..=count)
            .map(|i| format!("fact\nMap {n} sheet {i} has a footpath."))
            .collect::<Vec<_>>()
            .join("\n---\n");
        let id = play.cast(n, &text);
        for i in 0..count {
            facts.insert(EntryNo::new(id.get() + u64::from(i)).unwrap(), seat(n));
        }
    }
    check_offers(&play, &facts, seats, &[], seed);
    play.pass_due();
    check_offers(&play, &facts, seats, &[], seed);
    ballots(&mut play, seats, NORTH);
    check_offers(&play, &facts, seats, &[], seed);
    let group = play.talk.due(MAIN).unwrap().seats;
    assert_eq!(group.len(), usize::from(if seats <= 7 { seats } else { 5 }));
    let writer = group[0];
    let writer_card = relay(&play, writer, Duration::ZERO).page.unwrap();
    let cited = *writer_card
        .shown
        .ids
        .iter()
        .find(|id| facts.contains_key(id))
        .unwrap();
    let all_open = seats == 50 || seed / 48 % 3 != 1;
    let mut shown = BTreeSet::new();
    for &s in &group {
        if all_open || s == writer {
            let page = relay(&play, s, Duration::ZERO).page.unwrap();
            shown.extend(
                page.shown
                    .ids
                    .iter()
                    .filter(|id| facts.contains_key(id))
                    .copied(),
            );
            play.show(s.get(), page.shown.ids);
        }
    }
    if all_open {
        assert_eq!(
            shown.len(),
            facts.len(),
            "Incomplete group deal at seed {seed}"
        );
    }
    let objection = play.cast(
        writer.get(),
        &format!("objection --to A --because {cited}\nThe path is too narrow."),
    );
    play.pass_due();
    let seats_due = play.talk.due(MAIN).unwrap().seats;
    assert_eq!(seats_due.len(), 1);
    let debtor = seats_due[0];
    assert_ne!(debtor, writer);
    let page = relay(&play, debtor, Duration::ZERO).page.unwrap();
    let answer_fact = *page
        .shown
        .ids
        .iter()
        .find(|&&id| id != cited && facts.contains_key(&id))
        .unwrap();
    shown.extend(
        page.shown
            .ids
            .iter()
            .filter(|id| facts.contains_key(id))
            .copied(),
    );
    play.show(debtor.get(), page.shown.ids);
    play.cast(
        debtor.get(),
        &format!(
            "answer --to {objection} --because {answer_fact}\nThe path widens at the next gate."
        ),
    );
    check_offers(&play, &facts, seats, &[cited, answer_fact], seed);
    ballots(&mut play, seats, NORTH);
    let result = play.talk.result(MAIN).unwrap();
    assert_eq!(
        result.facts_not_shown,
        facts.len() - shown.len(),
        "Missing fact count at seed {seed}"
    );
    assert!(result.open_objections.is_empty());
    end(&play, Outcome::Answered);
}

#[test]
fn fact_deals_cover_even_seeds() {
    for seed in (0..1_008).step_by(2) {
        deal_play(seed);
    }
}

#[test]
fn fact_deals_cover_odd_seeds() {
    for seed in (1..1_008).step_by(2) {
        deal_play(seed);
    }
}

fn scores(play: &mut Play, numbers: &[(u8, u8)]) -> Vec<EntryNo> {
    assert!(numbers.len() <= 50);
    (1..=50)
        .zip(numbers)
        .map(|(seat, &(a, b))| play.cast(seat, &format!("score A={a} B={b}\nThe grade is clear.")))
        .collect()
}

fn result(play: &Play) -> Output {
    render(&play.talk, MAIN, Viewer::Person, Request::ResultJson(())).unwrap()
}

fn count_by_hand(
    play: &Play,
    first: &[EntryNo],
    last: &[EntryNo],
    sums: [[i64; 2]; 2],
    means: [&str; 2],
) {
    let out = result(play);
    let Some(Data::Result(data)) = out.data else {
        panic!("Missing result data")
    };
    for ((tally, ids), sum) in [data.first, data.last]
        .into_iter()
        .zip([first, last])
        .zip(sums)
    {
        let tally = tally.unwrap();
        assert_eq!(tally.counted, ids);
        assert_eq!(tally.points.iter().map(|p| p.sum).collect::<Vec<_>>(), sum);
    }
    let history = why(play);
    for mean in means {
        assert!(
            out.text.contains(mean) && history.contains(mean),
            "Mean differs from hand count"
        );
    }
}

#[test]
fn tied_count_and_three_changed_seats_match_a_hand_count() {
    let mut play = first(3, false);
    let first = scores(&mut play, &[(8, 3), (4, 8), (6, 4)]);
    play.pass_due();
    let last = scores(&mut play, &[(2, 8), (8, 2), (6, 6)]);
    // First: (8+4+6, 3+8+4). Last: (2+8+6, 8+2+6). Divide each sum by three.
    count_by_hand(
        &play,
        &first,
        &last,
        [[18, 15], [16, 16]],
        [
            "A              6.00        5.33\nB              5.00        5.33\n",
            "Ballots           3           3\nFirst vote, top options: A.\nLast vote, top options: A, B.\n",
        ],
    );
    assert!(
        !result(&play)
            .text
            .contains("No last ballot prefers another option.")
    );
    // Seat tops: A to B, B to A, A to the tied pair A, B.
    let history = why(&play);
    for (i, before, after) in [(0, "A", "B"), (1, "B", "A"), (2, "A", "A, B")] {
        assert!(history.contains(&format!(
            "s{} changed top options: {before} ({}) to {after} ({}).",
            i + 1,
            first[i],
            last[i]
        )));
    }
    assert_eq!(history.matches("changed top options:").count(), 3);
    end(&play, Outcome::Tied);
}

#[test]
fn a_ruling_can_differ_without_altering_either_count() {
    let mut play = first(3, true);
    let first = scores(&mut play, &[(8, 3), (7, 4), (6, 5)]);
    play.pass_due();
    let last = scores(&mut play, &[(10, 2), (8, 4), (9, 3)]);
    assert!(result(&play).text.contains("no ruling yet"));
    assert_eq!(rule(&mut play, 0, "B").exit(), 0);
    // First: (8+7+6, 3+4+5). Last: (10+8+9, 2+4+3). Divide each sum by three.
    count_by_hand(
        &play,
        &first,
        &last,
        [[21, 12], [27, 9]],
        [
            "A              7.00        9.00\nB              4.00        3.00\n",
            "Ballots           3           3\n",
        ],
    );
    assert!(why(&play).contains("No seat changed its top options."));
    let text = result(&play).text;
    for line in [
        "No last ballot prefers another option.",
        "Ruling: B.",
        "Use the route on public land.",
        "The ruling differs from the count.",
    ] {
        assert!(text.contains(line));
    }
    end(&play, Outcome::Ruled);
}

#[test]
fn the_view_against_counts_each_group_and_shows_a_reason_only_if_there_is_one() {
    let last = |reasons: [&str; 5]| {
        let mut play = Play::open_with_options(5, false, 1, &["North", "South", "East", "West"]);
        for n in 1..=5 {
            play.cast(n, &format!("fact\nSource {n} has a map."));
        }
        play.pass_due();
        for n in 1..=5 {
            play.cast(n, "score A=9 B=0 C=0 D=0");
        }
        play.pass_due();
        for (n, (points, reason)) in (1..).zip(
            [
                "A=9 B=0 C=0 D=0",
                "A=9 B=0 C=0 D=0",
                "A=5 B=6 C=0 D=0",
                "A=5 B=0 C=6 D=0",
                "A=5 B=0 C=0 D=6",
            ]
            .into_iter()
            .zip(reasons),
        ) {
            play.cast(n, &format!("score {points}\n{reason}"));
        }
        result(&play)
    };
    let out = last(["", "", "", "East is dry.", "West is dry."]);
    let Some(Data::Result(data)) = &out.data else {
        panic!("Missing result data")
    };
    assert_eq!(data.against_text, None);
    for part in [
        "2 of 5 ballots give no option more points than A.\nView against: 1 prefer B. 2 more ballots give other options more points than A.\n",
        "\nVIEW AGAINST, for B\nThe ballots that prefer it name no fact and give no reason.\n",
        "\nFirst vote, top options: A.\nLast vote, top options: A.\n",
    ] {
        assert!(out.text.contains(part), "{part}\n{}", out.text);
    }
    let out = last(["", "", "South is dry.", "", ""]);
    let start = "\nVIEW AGAINST, for B\nOne ballot that prefers it gives this reason:\n";
    let (_, reason) = out.text.split_once(start).unwrap();
    assert!(
        reason
            .lines()
            .next()
            .unwrap()
            .ends_with(" s3 | South is dry.")
    );
}

#[test]
fn a_last_vote_with_no_ballot_keeps_the_order_of_the_first_vote() {
    let mut play = first(3, false);
    scores(&mut play, &[(3, 8), (4, 9), (2, 7)]);
    play.pass_due();
    play.pass_due();
    let text = result(&play).text;
    for part in [
        "\nVOTES, average points, best first\nOption   First vote   Last vote\nB              8.00           -\nA              3.00           -\n",
        "\nFirst vote, top options: B.\nLast vote, top options: none.\n",
        "\nOPTIONS, best first\nOPTION B\n",
    ] {
        assert!(text.contains(part), "{part}\n{text}");
    }
    end(&play, Outcome::TooFew);
}

#[test]
fn the_minority_keeps_its_fact_and_the_unanswered_objection() {
    let mut play = first(5, false);
    let fact = play.talk.current(MAIN).unwrap().1.facts.by_seat[&seat(1)][0];
    let first = scores(&mut play, &[(8, 2), (8, 2), (8, 2), (2, 8), (2, 8)]);
    let debt = play.cast(1, "objection --to A\nThe gate has no ramp.");
    play.pass_due();
    play.pass_due();
    let mut last = scores(&mut play, &[(10, 2), (10, 2), (9, 3)]);
    for (n, b) in [(4, 9), (5, 8)] {
        play.show(n, vec![fact]);
        last.push(play.cast(
            n,
            &format!("score A=3 B={b} --because {fact}\nSouth has a ramp."),
        ));
    }
    // First: (8+8+8+2+2, 2+2+2+8+8). Last: (10+10+9+3+3, 2+2+3+9+8). Divide by five.
    count_by_hand(
        &play,
        &first,
        &last,
        [[28, 22], [35, 24]],
        [
            "A              5.60        7.00\nB              4.40        4.80\n",
            "Ballots           5           5\n",
        ],
    );
    let out = result(&play);
    let Some(Data::Result(data)) = out.data else {
        panic!("Missing result data")
    };
    let minority = data.last.as_ref().unwrap().against.as_ref().unwrap();
    assert_eq!(minority.ballots, last[3..]);
    assert_eq!(minority.option, OptionId::parse("B").unwrap());
    assert_eq!(minority.fact, Some(fact));
    assert_eq!(data.open_objections, [debt]);
    // Five facts; the group saw one of them.
    assert_eq!(data.facts_not_shown, 4);
    let objection = &data.open_objection_texts[0];
    assert_eq!(objection.option, OptionId::parse("A").unwrap());
    assert_eq!(objection.text, format!("{debt} s1 | The gate has no ramp."));
    for part in [
        "Top of the last vote: A. 3 of 5 ballots give no option more points than A.\nView against: 2 prefer B.\n".into(),
        format!("\nOBJECTION {debt} to A\n{debt} s1 | The gate has no ramp.\n"),
        format!("\nVIEW AGAINST, for B\nThe ballots that prefer it name this fact most often:\n{fact} "),
    ] {
        assert!(out.text.contains(&part), "{part}\n{}", out.text);
    }
    assert!(out.text.contains(&format!("Open objections: {debt}.")));
    assert!(
        out.text
            .contains("Facts the hall showed to no member of the group: 4.")
    );
    let history = why(&play);
    assert!(history.contains("The gate has no ramp."));
    assert!(history.contains("No seat changed its top options."));
    end(&play, Outcome::Answered);
}

fn vote_in(changes: &[(&str, &str)]) -> Play {
    let mut source = Format::builtin("decision").unwrap().source().to_owned();
    for (from, to) in changes {
        assert!(source.contains(from), "{from}");
        source = source.replace(from, to);
    }
    let format = Format::parse(&source).unwrap();
    let mut play = Play::open_in(format, 3, false, 1, &["North", "South"]);
    for n in 1..=3 {
        play.cast(n, &format!("fact\nSource {n} has a map."));
    }
    play.pass_due();
    play
}

#[test]
fn a_talk_with_one_counted_vote_has_no_first_vote_to_compare() {
    let mut play = vote_in(&[(
        "shift = [\"first_vote\", \"last_vote\"]",
        "shift = [\"last_vote\"]",
    )]);
    for n in 1..=3 {
        play.cast(n, "score A=2 B=7\nSouth is dry.");
    }
    play.pass_due();
    let card = play.talk.card(MAIN, seat(1), &KEY, false).unwrap();
    assert_eq!(play.talk.current(MAIN).unwrap().0.step, 5);
    assert_eq!((card.own_first, card.first_superseded), (None, false));
    for n in 1..=3 {
        play.cast(n, "score A=9 B=1\nNorth is near.");
    }
    let result = play.talk.result(MAIN).unwrap();
    assert_eq!(result.outcome, Some(Outcome::Answered));
    assert!(result.first.is_none());
    assert!(result.last.is_some());
    replay(&play.talk);
}

#[test]
fn a_vote_for_a_number_is_refused_as_a_wrong_form() {
    let mut play = vote_in(&[
        (
            "kind = \"score\", form = \"score\", on = \"option\", range = [0, 10]",
            "kind = \"number\", form = \"number\"",
        ),
        ("count = \"points\"", "count = \"median\""),
    ]);
    for answer in ["number 14\nNorth is near.", "number\n14"] {
        assert_eq!(
            play.say(&play.code(1), answer),
            Reply::Refused(Refusal::Answer(AnswerError::Form(Fault::Word)))
        );
    }
}
