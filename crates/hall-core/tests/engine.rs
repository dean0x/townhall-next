#![cfg(test)]

use std::time::Duration;

use hall_core::engine::{Env, Input, Open, Reply, Say, decide};
use hall_core::entry::{Door, RequestId, SeatId, TalkId, TrackId};
use hall_core::format::Format;
use hall_core::talk::{Outcome, Talk};
use hall_core::text::AnswerInput;

const KEY: [u8; 32] = [7; 32];
const SEED: [u8; 32] = [9; 32];
const TRACK: TrackId = TrackId { panel: 0, grp: 0 };

fn env(seconds: u64) -> Env<'static> {
    Env {
        at: 21,
        since_last: Duration::from_secs(seconds),
        key: &KEY,
        seed: &SEED,
    }
}

fn id(text: &str) -> RequestId {
    RequestId::new(text.into()).unwrap()
}
fn seat(n: u16) -> SeatId {
    SeatId::new(n).unwrap()
}

fn empty() -> Talk {
    Talk::new(
        TalkId::parse("t9m1").unwrap(),
        Format::builtin("decision").unwrap(),
    )
}

fn open_input(request: &str, ruling: bool, door: Door) -> Input<'static> {
    Input::Open(Open {
        id: id(request),
        question: "Which path?",
        options: &["North", "South"],
        seats: 3,
        width: 5,
        ruling,
        groups: 1,
        stay: false,
        again: false,
        door,
    })
}

fn open(talk: &mut Talk, ruling: bool) {
    assert_eq!(
        send(talk, open_input("open", ruling, Door::Terminal), 0).exit(),
        0
    );
}

fn code(talk: &Talk, n: u16) -> String {
    talk.card(TRACK, seat(n), &KEY, false)
        .unwrap()
        .code
        .unwrap()
}

fn say(talk: &mut Talk, code: &str, source: &str, at: u64) -> Reply {
    let decision = decide(
        talk,
        Input::Say(Say {
            code,
            answer: AnswerInput::Relay(source),
            door: Door::Relay,
        }),
        &env(at),
    )
    .unwrap();
    for row in decision.drafts {
        row.apply(talk).unwrap();
    }
    decision.reply
}

#[test]
fn same_code_on_two_doors_has_one_receipt_and_no_speculative_effect() {
    let mut talk = empty();
    open(&mut talk, false);
    let code = code(&talk, 1);
    let before = talk.clone();
    let first = decide(
        &talk,
        Input::Say(Say {
            code: &code,
            answer: AnswerInput::Cli {
                head: &["fact"],
                body: "Alpha\n---\nBeta\n",
            },
            door: Door::Cli,
        }),
        &env(0),
    )
    .unwrap();
    assert!(talk == before);
    assert_eq!(first.drafts.len(), 2);
    let mut staged = talk.clone();
    for row in &first.drafts {
        row.apply(&mut staged).unwrap();
    }
    assert!(talk == before);
    assert_eq!(
        first.reply,
        say(&mut staged, &code, "fact\nRival answer", 0)
    );
    assert_eq!(staged.entries().count(), before.entries().count() + 2);
}

#[test]
fn exactly_at_the_limit_cannot_supply_a_counted_answer() {
    let mut talk = empty();
    open(&mut talk, false);
    let code = code(&talk, 1);
    assert_eq!(say(&mut talk, &code, "fact\nLate fact", 900).exit(), 3);
    assert_eq!(talk.result(TRACK).unwrap().outcome, Some(Outcome::TooFew));
    let closes = talk
        .entries()
        .filter(|row| row.row.close_key().is_some())
        .count();
    assert_eq!(closes, 1);
    let tick = decide(&talk, Input::Limit(TRACK), &env(1)).unwrap();
    assert!(tick.drafts.is_empty());
}

fn send(talk: &mut Talk, input: Input<'_>, seconds: u64) -> Reply {
    let decision = decide(talk, input, &env(seconds)).unwrap();
    for row in decision.drafts {
        row.apply(talk).unwrap();
    }
    decision.reply
}

fn tick(talk: &mut Talk, seconds: u64) {
    send(talk, Input::Limit(TRACK), seconds);
}

fn fill(talk: &mut Talk, source: [&str; 3]) {
    for (i, source) in (1..=3).zip(source) {
        let code = code(talk, i);
        assert_eq!(say(talk, &code, source, 0).exit(), 0);
    }
}

fn step(talk: &Talk) -> u16 {
    talk.current(TRACK).unwrap().0.step
}

fn first(talk: &mut Talk, ruling: bool) {
    open(talk, ruling);
    fill(
        talk,
        [
            "fact\nNorth has a road.",
            "fact\nSouth has a bridge.",
            "pass",
        ],
    );
    fill(talk, ["pass"; 3]);
    assert_eq!(step(talk), 3);
}

fn vote(a: u8, b: u8) -> String {
    format!("score A={a} B={b}\nTravel time.")
}

fn finish_first(talk: &mut Talk) {
    fill(talk, [&vote(8, 4), &vote(7, 5), "pass"]);
    fill(talk, ["pass"; 3]);
    assert_eq!(step(talk), 5);
}

fn order(
    talk: &mut Talk,
    text: &str,
    from: Option<&str>,
    actor: hall_core::engine::Control,
    at: u64,
) -> Reply {
    send(
        talk,
        Input::Order(hall_core::engine::GiveOrder {
            id: id(&format!("order-{}-{text}", talk.entries().count())),
            track: TRACK,
            actor,
            text,
            from,
            retire: None,
        }),
        at,
    )
}

#[test]
fn given_options_stay_first_and_agent_options_follow_the_saved_lot() {
    let mut talk = empty();
    open(&mut talk, false);
    fill(&mut talk, ["pass"; 3]);
    let lot = talk.current(TRACK).unwrap().1.lot.clone();
    for s in lot.iter().rev() {
        let code = code(&talk, s.get());
        say(&mut talk, &code, &format!("option\nRoute {s}"), 0);
    }
    let options = &talk.current(TRACK).unwrap().1.options;
    let bodies: Vec<_> = options
        .iter()
        .map(|o| talk.entry(o.entry).unwrap().body.as_deref().unwrap())
        .collect();
    let expected: Vec<_> = ["North".into(), "South".into()]
        .into_iter()
        .chain(lot.iter().map(|s| format!("Route {s}")))
        .collect();
    assert_eq!(bodies, expected);
}

#[test]
fn no_restart_order_keeps_receipts_but_refuses_old_unused_codes() {
    use hall_core::engine::{Control, Refusal};
    let mut talk = empty();
    open(&mut talk, false);
    let old_used = code(&talk, 1);
    let old_unused = code(&talk, 2);
    let receipt = say(&mut talk, &old_used, "fact\nOld fact", 0);
    assert!(matches!(
        order(&mut talk, "Use only daylight", None, Control::Terminal, 0),
        Reply::Ordered { restart: None, .. }
    ));
    assert_eq!(say(&mut talk, &old_used, "not a valid form!", 0), receipt);
    let new_code = code(&talk, 2);
    assert!(matches!(
        say(&mut talk, &new_code, "fact\nNew fact", 0),
        Reply::Saved(_)
    ));
    let rows = talk.entries().count();
    assert_eq!(
        say(&mut talk, &old_unused, "pass", 0),
        Refusal::NewOrder { card: 0, newest: 1 }.into()
    );
    assert_eq!(talk.entries().count(), rows);
}

#[test]
fn restart_zeros_the_vote_and_leaves_old_receipts_valid() {
    use hall_core::engine::{Control, Refusal};
    let mut talk = empty();
    first(&mut talk, false);
    let used = code(&talk, 1);
    let unused = code(&talk, 3);
    let receipt = say(&mut talk, &used, &vote(10, 0), 0);
    assert!(matches!(
        order(
            &mut talk,
            "Stay below budget",
            None,
            Control::Lead(Door::Relay),
            0
        ),
        Reply::Ordered {
            voided: 1,
            restart: Some(3),
            ..
        }
    ));
    assert_eq!(talk.due(TRACK).unwrap().seats.len(), 3);
    assert_eq!(talk.due(TRACK).unwrap().holding.len(), 3);
    assert_eq!(say(&mut talk, &used, "pass", 0), receipt);
    assert_eq!(say(&mut talk, &unused, &vote(10, 0), 0).exit(), 4);
    assert_eq!(
        order(
            &mut talk,
            "Try another limit",
            None,
            Control::Lead(Door::Relay),
            0
        ),
        Refusal::LeadRestart.into()
    );
    assert!(matches!(
        order(&mut talk, "Stay below budget", None, Control::Terminal, 0),
        Reply::InForce { order: 1, .. }
    ));
    fill(&mut talk, [&vote(0, 10), &vote(0, 10), "pass"]);
    finish_first_from_discussion(&mut talk);
    fill(&mut talk, [&vote(0, 10), &vote(0, 10), "pass"]);
    let result = talk.result(TRACK).unwrap();
    assert_eq!(result.first.as_ref().unwrap().points[0].sum, 0);
    assert_eq!(result.last.as_ref().unwrap().points[1].sum, 20);
    assert_eq!(say(&mut talk, &used, "malformed", 0), receipt);
}

fn finish_first_from_discussion(talk: &mut Talk) {
    fill(talk, ["pass"; 3]);
}

#[test]
fn only_the_latest_ballot_revision_counts_and_pass_does_not_replace_it() {
    use hall_core::text::OptionId;
    let mut talk = empty();
    first(&mut talk, false);
    let old = code(&talk, 1);
    let first_receipt = say(&mut talk, &old, &vote(10, 0), 0);
    assert!(
        talk.card(TRACK, seat(1), &KEY, true)
            .unwrap()
            .code
            .is_none()
    );
    let revision = code(&talk, 1);
    let revised = say(&mut talk, &revision, &vote(0, 10), 0);
    assert_ne!(revised, first_receipt);
    let new_code = code(&talk, 1);
    assert_eq!(say(&mut talk, &new_code, "pass", 0), revised);
    assert_eq!(say(&mut talk, &old, &vote(9, 1), 0), first_receipt);
    let pass = code(&talk, 2);
    assert!(matches!(say(&mut talk, &pass, "pass", 0), Reply::Saved(_)));
    let after_pass = code(&talk, 2);
    assert!(matches!(
        say(&mut talk, &after_pass, &vote(0, 10), 0),
        Reply::Saved(_)
    ));
    let code3 = code(&talk, 3);
    say(&mut talk, &code3, "pass", 0);
    let counted = talk
        .close_for(
            talk.entries()
                .find(|r| {
                    matches!(r.row.action, hall_core::entry::Action::Close) && r.row.place.step == 3
                })
                .unwrap()
                .row
                .place,
        )
        .unwrap();
    assert_eq!(counted.counted.len(), 2);
    assert_eq!(
        counted.tally.as_ref().unwrap().top,
        [OptionId::parse("B").unwrap()]
    );
    assert_eq!(say(&mut talk, &old, &vote(0, 10), 0), first_receipt);
}

#[test]
fn ruling_requires_the_present_run_and_restarts_last_after_release() {
    use hall_core::engine::{Control, Refusal, Rule};
    use hall_core::text::OptionId;
    let mut talk = empty();
    first(&mut talk, true);
    finish_first(&mut talk);
    let old = code(&talk, 1);
    let receipt = say(&mut talk, &old, &vote(9, 3), 0);
    for i in [2, 3] {
        let c = code(&talk, i);
        say(&mut talk, &c, &vote(7, 1), 0);
    }
    assert!(talk.due(TRACK).unwrap().ruling);
    assert!(talk.ballots_released(TRACK));
    assert_eq!(
        order(
            &mut talk,
            "Try a check",
            Some("ruling"),
            Control::Terminal,
            0
        ),
        Refusal::OrderStep.into()
    );
    assert!(matches!(
        order(&mut talk, "Include tolls", None, Control::Terminal, 0),
        Reply::Ordered {
            restart: Some(5),
            voided: 3,
            after_release: true,
            ..
        }
    ));
    assert!(!talk.ballots_released(TRACK));
    assert_eq!(talk.due(TRACK).unwrap().seats.len(), 3);
    assert_eq!(say(&mut talk, &old, "pass", 0), receipt);
    let pick = |run| {
        Input::Rule(Rule {
            id: id("pick"),
            track: TRACK,
            actor: Control::Terminal,
            run,
            choice: OptionId::parse("A"),
            reason: "Policy requires it.",
        })
    };
    assert_eq!(
        send(&mut talk, pick(0), 0),
        Refusal::WrongRun { current: 1 }.into()
    );
    fill(&mut talk, [&vote(1, 8), &vote(2, 9), "pass"]);
    assert_eq!(send(&mut talk, pick(1), 0).exit(), 0);
    let result = talk.result(TRACK).unwrap();
    assert_eq!(result.outcome, Some(Outcome::Ruled));
    assert_eq!(result.ruling.unwrap().1, OptionId::parse("A"));
    assert_eq!(
        result.last.as_ref().unwrap().top,
        [OptionId::parse("B").unwrap()]
    );
    assert_eq!(result.last.as_ref().unwrap().counted.len(), 2);
    replay(&talk);
}

fn replay(talk: &Talk) -> Talk {
    use hall_core::entry::Entry;
    let mut replay = empty();
    for row in talk.entries() {
        let entry = Entry {
            row: row.row.clone(),
            n: row.n,
            hash: row.body.as_ref().map(|_| [1; 32]),
            sum: [2; 32],
        };
        hall_core::talk::apply(&mut replay, entry, row.body.clone()).unwrap();
    }
    assert!(talk == &replay);
    replay
}

#[test]
fn an_agent_opens_a_talk_as_its_lead() {
    use hall_core::view::{Request, Viewer, render};

    let mut talk = empty();
    send(&mut talk, open_input("open", false, Door::Cli), 0);
    for state in [&talk, &replay(&talk)] {
        let text = render(state, TRACK, Viewer::Person, Request::Why(None))
            .unwrap()
            .text;
        for line in [
            "e1 lead | Which path?",
            "e2 lead | North",
            "e3 lead | South",
        ] {
            assert!(text.contains(line), "Missing line: {line}");
        }
    }
}

#[test]
fn a_lead_order_and_stop_keep_their_author() {
    use hall_core::engine::{Control, Stop};
    use hall_core::entry::Author;
    use hall_core::view::{Request, Viewer, render};

    let mut talk = empty();
    open(&mut talk, false);
    let actor = Control::Lead(Door::Terminal);
    let Reply::Ordered { entry, .. } = order(&mut talk, "Check the map.", None, actor, 0) else {
        panic!("Expected an order");
    };
    let stop = || {
        Input::Stop(Stop {
            id: id("stop"),
            track: TRACK,
            actor,
            reason: Some("The route is closed."),
        })
    };
    assert_eq!(send(&mut talk, stop(), 0).exit(), 0);
    for state in [&talk, &replay(&talk)] {
        let text = render(state, TRACK, Viewer::Person, Request::Why(None))
            .unwrap()
            .text;
        assert!(text.contains("e5 lead | Check the map."));
        assert!(text.contains("e6 lead | The route is closed."));
        assert_eq!(state.entry(entry).unwrap().author(), Author::Lead);
    }
}

#[test]
fn a_lead_ruling_keeps_its_author_and_receipt() {
    use hall_core::engine::{Control, Rule};
    use hall_core::entry::Author;
    use hall_core::text::OptionId;
    use hall_core::view::{Request, Viewer, render};

    let mut talk = empty();
    first(&mut talk, true);
    finish_first(&mut talk);
    fill(&mut talk, [&vote(8, 4), &vote(7, 5), "pass"]);
    let rule = || {
        Input::Rule(Rule {
            id: id("ruling"),
            track: TRACK,
            actor: Control::Lead(Door::Terminal),
            run: 0,
            choice: OptionId::parse("A"),
            reason: "North is shorter.",
        })
    };
    let Reply::Saved(n) = send(&mut talk, rule(), 0) else {
        panic!("Expected a ruling receipt");
    };
    for state in [&talk, &replay(&talk)] {
        let text = render(state, TRACK, Viewer::Person, Request::Result(()))
            .unwrap()
            .text;
        assert!(
            text.lines()
                .any(|line| line.ends_with(" lead | North is shorter."))
        );
        assert_eq!(state.entry(n).unwrap().author(), Author::Lead);
        let repeat = decide(state, rule(), &env(0)).unwrap();
        assert_eq!(repeat.reply, Reply::Saved(n));
        assert!(repeat.drafts.is_empty());
    }
}

#[test]
fn a_request_id_names_one_kind_of_act() {
    use hall_core::engine::{Control, Refusal, Rule, Stop};
    use hall_core::entry::EntryNo;

    let mut talk = empty();
    open(&mut talk, false);
    let rule = Input::Rule(Rule {
        id: id("open"),
        track: TRACK,
        actor: Control::Terminal,
        run: 0,
        choice: None,
        reason: "The map does not show a route.",
    });
    let stop = |request| {
        Input::Stop(Stop {
            id: id(request),
            track: TRACK,
            actor: Control::Terminal,
            reason: None,
        })
    };
    let mut replies = Vec::new();
    for input in [rule, stop("open")] {
        let decision = decide(&talk, input, &env(0)).unwrap();
        assert!(decision.drafts.is_empty());
        replies.push(decision.reply);
    }
    assert_eq!(
        send(&mut talk, stop("stop"), 0),
        Reply::Saved(EntryNo::new(5).unwrap())
    );
    let repeated = decide(&talk, stop("stop"), &env(0)).unwrap();
    assert_eq!(repeated.reply, Reply::Saved(EntryNo::new(5).unwrap()));
    assert!(repeated.drafts.is_empty());
    let open = |request| open_input(request, false, Door::Terminal);
    let repeated = decide(&talk, open("open"), &env(0)).unwrap();
    assert_eq!(repeated.reply, Reply::Saved(EntryNo::new(1).unwrap()));
    assert!(repeated.drafts.is_empty());
    let decision = decide(&talk, open("stop"), &env(0)).unwrap();
    assert!(decision.drafts.is_empty());
    replies.push(decision.reply);
    assert_eq!(replies, [Reply::Refused(Refusal::Form); 3]);
}

fn rejects_rows(rows: Vec<(&str, &Talk, hall_core::talk::Saved)>) {
    use hall_core::entry::{Entry, EntryNo};
    use hall_core::talk::{ApplyError, apply};

    let mut failures = Vec::new();
    for (name, before, saved) in rows {
        let mut talk = before.clone();
        let result = apply(
            &mut talk,
            Entry {
                n: EntryNo::new(before.entries().count() as u64 + 1).unwrap(),
                row: saved.row,
                hash: saved.body.as_ref().map(|_| [0; 32]),
                sum: [0; 32],
            },
            saved.body,
        );
        if result != Err(ApplyError::Row) || &talk != before {
            failures.push((name, result, &talk == before));
        }
    }
    assert!(
        failures.is_empty(),
        "Rows must leave the talk unchanged: {failures:?}"
    );
}

#[test]
fn replay_checks_rosters_and_start_places() {
    use hall_core::talk::Payload;

    let mut talk = empty();
    open(&mut talk, false);
    let empty = empty();
    let open = talk.entries().next().unwrap().clone();
    let mut width = open.clone();
    let mut seats = open.clone();
    if let Payload::Open(roster) = &mut width.row.data.value {
        roster.width = 0;
    }
    if let Payload::Open(roster) = &mut seats.row.data.value {
        roster.seats[1] = roster.seats[0];
    }
    let mut active = talk.entries().last().unwrap().clone();
    active.row.place.step = 2;
    let mut unknown = active.clone();
    unknown.row.place.step = 9;
    let mut lap = active.clone();
    lap.row.place.lap = 0;
    rejects_rows(vec![
        ("width", &empty, width),
        ("roster seats", &empty, seats),
        ("active lap", &talk, active),
        ("step number", &talk, unknown),
        ("lap number", &talk, lap),
    ]);
}

#[test]
fn replay_checks_when_a_seat_can_say() {
    use hall_core::engine::{Control, Stop};
    use hall_core::entry::Entry;
    use hall_core::entry::{Action, Arrival};
    use hall_core::talk::{Payload, apply};

    let mut full = empty();
    open(&mut full, false);
    let mut prefix = empty();
    for saved in full.entries() {
        let mut row = saved.row.clone();
        if let Payload::Start(plan) = &mut row.data.value {
            plan.eligible.retain(|s| *s != seat(3));
            plan.holds.retain(|s| *s != seat(3));
        }
        apply(
            &mut prefix,
            Entry {
                n: saved.n,
                row,
                hash: saved.body.as_ref().map(|_| [0; 32]),
                sum: [0; 32],
            },
            saved.body.clone(),
        )
        .unwrap();
    }
    let mut stopped = full.clone();
    let stop = decide(
        &stopped,
        Input::Stop(Stop {
            id: id("stop"),
            track: TRACK,
            actor: Control::Terminal,
            reason: None,
        }),
        &env(0),
    )
    .unwrap();
    stop.drafts[0].apply(&mut stopped).unwrap();
    let card = code(&full, 3);
    let Reply::Saved(n) = say(&mut full, &card, "fact\nThe north path is clear.", 0) else {
        panic!("Expected a fact receipt");
    };
    let fact = full.entry(n).unwrap().clone();
    let mut closed = full.clone();
    tick(&mut closed, 900);
    let mut late = fact.clone();
    if let Action::Say { key, arrival, .. } = &mut late.row.action {
        key.seat = seat(2);
        *arrival = Arrival::Late;
    }
    late.row.used = Duration::from_secs(900);
    let mut absent = late.clone();
    absent.row.place.lap = 2;
    let mut open = late.clone();
    open.row.used = Duration::ZERO;
    let mut gap = late.clone();
    if let Action::Say { key, .. } = &mut gap.row.action {
        key.part = 1;
    }
    let mut ord = fact.clone();
    ord.row.ord = 7;
    rejects_rows(vec![
        ("ineligible seat", &prefix, fact.clone()),
        ("stopped talk", &stopped, fact),
        ("late to an unknown place", &closed, absent),
        ("late to an open lap", &prefix, open),
        ("late part without its first part", &closed, gap),
        ("order on an answer", &prefix, ord),
    ]);
}

#[test]
fn replay_checks_record_bodies_and_orders() {
    use hall_core::entry::Action;
    use hall_core::talk::{Payload, Saved, Shown};

    let mut talk = empty();
    open(&mut talk, false);
    let expired = decide(&talk, Input::Limit(TRACK), &env(900)).unwrap();
    let saved = |i: usize| Saved {
        n: expired.drafts[i].n,
        row: expired.drafts[i].draft.row.clone(),
        body: Some("A note.".into()),
    };
    let close = saved(0);
    let result = saved(1);
    let mut closed = talk.clone();
    expired.drafts[0].apply(&mut closed).unwrap();
    let mut bad_order = close.clone();
    bad_order.row.ord = 7;
    bad_order.body = None;
    let mut start = talk.entries().last().unwrap().clone();
    start.row.place.step = 2;
    start.body = Some("A note.".into());
    let mut shown = close.clone();
    shown.row.action = Action::Shown(seat(1));
    shown.row.data.value = Payload::Shown(Shown {
        ids: vec![],
        page: 1,
        act_card: true,
        version: 1,
    });
    let mut shown_order = shown.clone();
    shown_order.row.ord = 7;
    shown_order.body = None;
    rejects_rows(vec![
        ("body on close", &talk, close),
        ("body on result", &closed, result),
        ("body on start", &closed, start),
        ("body on shown", &talk, shown),
        ("order on close", &talk, bad_order),
        ("order on shown", &talk, shown_order),
    ]);
}

#[test]
fn replay_checks_where_and_what_a_ruling_decides() {
    use hall_core::engine::{Control, Rule};
    use hall_core::talk::Saved;
    use hall_core::text::OptionId;

    let mut talk = empty();
    first(&mut talk, true);
    let early = talk.clone();
    finish_first(&mut talk);
    fill(&mut talk, [&vote(8, 4), &vote(7, 5), "pass"]);
    let rule = decide(
        &talk,
        Input::Rule(Rule {
            id: id("rule"),
            track: TRACK,
            actor: Control::Terminal,
            run: 0,
            choice: OptionId::parse("A"),
            reason: "North is shorter.",
        }),
        &env(0),
    )
    .unwrap();
    let draft = &rule.drafts[0];
    let mut wrong_step = Saved {
        n: draft.n,
        row: draft.draft.row.clone(),
        body: draft.draft.body.clone(),
    };
    wrong_step.row.place = early.current(TRACK).unwrap().0;
    let mut unknown_choice = wrong_step.clone();
    unknown_choice.row.place = talk.current(TRACK).unwrap().0;
    unknown_choice.row.data.value = hall_core::talk::Payload::Rule {
        choice: OptionId::parse("C"),
        lead: false,
    };
    rejects_rows(vec![
        ("ruling step", &early, wrong_step),
        ("ruling option", &talk, unknown_choice),
    ]);
}

#[test]
fn timeout_at_last_rejects_a_ballot_and_count_by_hand_is_exact() {
    use hall_core::text::OptionId;
    let mut talk = empty();
    first(&mut talk, false);
    finish_first(&mut talk);
    let c1 = code(&talk, 1);
    let c2 = code(&talk, 2);
    let c3 = code(&talk, 3);
    let late = vote(0, 10);
    say(&mut talk, &c1, &vote(10, 0), 0);
    say(&mut talk, &c2, &vote(2, 9), 0);
    assert_eq!(say(&mut talk, &c3, &late, 600).exit(), 3);
    let result = talk.result(TRACK).unwrap();
    let tally = result.last.as_ref().unwrap();
    assert_eq!(result.outcome, Some(Outcome::Answered));
    assert_eq!(tally.counted.len(), 2);
    assert_eq!(
        tally.points.iter().map(|p| p.sum).collect::<Vec<_>>(),
        [12, 9]
    );
    assert_eq!(
        tally.against.as_ref().unwrap().option,
        OptionId::parse("B").unwrap()
    );
    replay(&talk);
}

#[test]
fn tie_all_pass_no_ruling_and_stop_are_distinct() {
    use hall_core::engine::{Control, Stop};
    for (ruling, ballots, expected) in [
        (
            false,
            [vote(9, 0), vote(0, 9), "pass".into()],
            Outcome::Tied,
        ),
        (
            false,
            ["pass".into(), "pass".into(), "pass".into()],
            Outcome::TooFew,
        ),
        (
            true,
            [vote(9, 0), vote(0, 8), "pass".into()],
            Outcome::NoRuling,
        ),
    ] {
        let mut talk = empty();
        first(&mut talk, ruling);
        finish_first(&mut talk);
        fill(&mut talk, ballots.each_ref().map(String::as_str));
        tick(&mut talk, 72 * 3600);
        assert_eq!(talk.result(TRACK).unwrap().outcome, Some(expected));
        replay(&talk);
    }
    let mut talk = empty();
    open(&mut talk, false);
    let used = code(&talk, 1);
    let unused = code(&talk, 2);
    let receipt = say(&mut talk, &used, "pass", 0);
    let stop = || {
        Input::Stop(Stop {
            id: id("stop"),
            track: TRACK,
            actor: Control::Terminal,
            reason: None,
        })
    };
    let reply = send(&mut talk, stop(), 0);
    assert_eq!(send(&mut talk, stop(), 0), reply);
    assert_eq!(talk.result(TRACK).unwrap().outcome, Some(Outcome::Stopped));
    assert_eq!(say(&mut talk, &used, "bad!", 0), receipt);
    assert_eq!(say(&mut talk, &unused, "pass", 0).exit(), 6);
    replay(&talk);
}

#[test]
fn late_text_after_a_successful_timeout_does_not_enter_the_card() {
    let mut talk = empty();
    open(&mut talk, false);
    let c3 = code(&talk, 3);
    for i in [1, 2] {
        let c = code(&talk, i);
        say(&mut talk, &c, &format!("fact\nSource {i}"), 0);
    }
    let late = say(&mut talk, &c3, "fact\nDelayed fact", 900);
    assert!(matches!(late, Reply::Late(_)));
    let Reply::Late(late_id) = late else {
        return;
    };
    assert_eq!(say(&mut talk, &c3, "pass", 0), Reply::Saved(late_id));
    assert!(
        !talk
            .card(TRACK, seat(1), &KEY, false)
            .unwrap()
            .facts
            .contains(&late_id)
    );
    replay(&talk);
}

#[test]
fn reboot_uses_only_logged_awake_time_and_next_act_includes_queue_time() {
    let mut talk = empty();
    open(&mut talk, false);
    let c1 = code(&talk, 1);
    let c2 = code(&talk, 2);
    say(&mut talk, &c1, "fact\nSource one", 300);
    let mut restored = replay(&talk);
    let after_sleep = Env {
        at: 21 + 8 * 3600,
        ..env(0)
    };
    assert!(
        decide(&restored, Input::Limit(TRACK), &after_sleep)
            .unwrap()
            .drafts
            .is_empty()
    );
    assert_eq!(
        restored.time_used(TRACK).unwrap().0,
        Duration::from_secs(300)
    );
    assert_eq!(say(&mut restored, &c2, "fact\nSource two", 600).exit(), 3);
    assert_eq!(
        restored.result(TRACK).unwrap().outcome,
        Some(Outcome::TooFew)
    );
}

#[test]
fn orders_during_option_and_discussion_choose_only_a_started_step() {
    use hall_core::engine::{Control, Refusal};
    let mut talk = empty();
    open(&mut talk, false);
    fill(&mut talk, ["pass"; 3]);
    assert_eq!(
        order(
            &mut talk,
            "Not yet",
            Some("first_vote"),
            Control::Terminal,
            0
        ),
        Refusal::OrderStep.into()
    );
    assert!(matches!(
        order(&mut talk, "New option goal", None, Control::Terminal, 0),
        Reply::Ordered { restart: None, .. }
    ));
    fill(&mut talk, ["pass"; 3]);
    fill(&mut talk, [&vote(8, 4), &vote(7, 5), "pass"]);
    let c = code(&talk, 1);
    let receipt = say(&mut talk, &c, "objection --to A\nFirst objection", 0);
    assert!(matches!(
        order(&mut talk, "New discussion goal", None, Control::Terminal, 0),
        Reply::Ordered {
            restart: Some(3),
            voided: 2,
            ..
        }
    ));
    assert_eq!(say(&mut talk, &c, "pass", 0), receipt);
    assert_eq!(step(&talk), 3);
}

#[test]
fn normalized_equal_options_are_one_option_and_a_closed_talk_can_reopen() {
    use hall_core::engine::Control;
    let mut talk = empty();
    send(
        &mut talk,
        Input::Open(Open {
            id: id("open"),
            question: "Which path?",
            options: &["Road around", "Road  AROUND!"],
            seats: 3,
            width: 5,
            ruling: false,
            groups: 1,
            stay: false,
            again: false,
            door: Door::Terminal,
        }),
        0,
    );
    fill(&mut talk, ["pass"; 3]);
    fill(&mut talk, ["pass"; 3]);
    assert_eq!(talk.result(TRACK).unwrap().outcome, Some(Outcome::TooFew));
    let close = talk.close_for(talk.current(TRACK).unwrap().0).unwrap();
    assert_eq!(close.joined.iter().map(Vec::len).collect::<Vec<_>>(), [2]);
    assert!(matches!(
        order(
            &mut talk,
            "Find two routes",
            Some("options"),
            Control::Terminal,
            0
        ),
        Reply::Ordered {
            restart: Some(2),
            ..
        }
    ));
    assert_eq!(step(&talk), 2);
    assert!(talk.result(TRACK).is_none());
}

#[test]
fn a_silent_seat_can_act_but_does_not_hold_the_next_step() {
    let mut talk = empty();
    open(&mut talk, false);
    for i in [1, 2] {
        let c = code(&talk, i);
        say(&mut talk, &c, &format!("fact\nSource {i}"), 0);
    }
    tick(&mut talk, 900);
    assert_eq!(step(&talk), 2);
    let due = talk.due(TRACK).unwrap();
    assert!(due.seats.contains(&seat(3)));
    assert!(!due.holding.contains(&seat(3)));
    for i in [3, 1, 2] {
        let c = code(&talk, i);
        say(&mut talk, &c, "pass", 0);
    }
    assert_eq!(step(&talk), 3);
    assert!(talk.due(TRACK).unwrap().holding.contains(&seat(3)));
}

#[test]
fn a_secret_refusal_precedes_the_immutable_receipt() {
    use hall_core::engine::Refusal;
    use hall_core::text::AnswerError;
    let mut talk = empty();
    open(&mut talk, false);
    let c = code(&talk, 1);
    say(&mut talk, &c, "pass", 0);
    let answer = ["fact\n", "-----BEGIN ", "PRIVATE KEY-----"].concat();
    assert!(matches!(
        say(&mut talk, &c, &answer, 0),
        Reply::Refused(Refusal::Answer(AnswerError::Secret(_)))
    ));
    let bad = format!("{c}x");
    assert_eq!(say(&mut talk, &bad, "pass", 0), Refusal::Code.into());
}

fn large_first(talk: &mut Talk, seats: u16) {
    send(
        talk,
        Input::Open(Open {
            id: id("open"),
            question: "Which path?",
            options: &["North", "South"],
            seats,
            width: 5,
            ruling: false,
            groups: 1,
            stay: false,
            again: false,
            door: Door::Terminal,
        }),
        0,
    );
    for i in 1..=seats {
        let c = code(talk, i);
        let facts = format!(
            "fact\nSource {i} of the north route\n---\nSource {i} of the south route\n---\nSource {i} of the west route"
        );
        assert_eq!(say(talk, &c, &facts, 0).exit(), 0);
    }
    for s in talk.due(TRACK).unwrap().seats {
        let c = code(talk, s.get());
        assert_eq!(say(talk, &c, "pass", 0).exit(), 0);
    }
}

fn show(talk: &mut Talk, seat: SeatId, ids: Vec<hall_core::entry::EntryNo>) -> Reply {
    use hall_core::talk::Shown;
    send(
        talk,
        Input::Shown {
            place: talk.current(TRACK).unwrap().0,
            order: talk.newest_order(),
            seat,
            shown: Shown {
                ids,
                page: 1,
                act_card: true,
                version: 1,
            },
            door: Door::Relay,
        },
        0,
    )
}

#[test]
fn small_cards_offer_all_facts_even_to_their_authors() {
    let mut talk = empty();
    large_first(&mut talk, 12);
    let (_, first) = talk.current(TRACK).unwrap();
    assert_eq!(first.facts.lot.len(), 36);
    assert_eq!(first.facts.by_seat.len(), 12);
    assert!(
        first
            .facts
            .by_seat
            .values()
            .all(|ids| ids == &first.facts.lot)
    );
}

#[test]
fn the_large_discussion_deal_covers_every_fact_without_own_facts() {
    use hall_core::entry::Author;
    use std::collections::BTreeSet;
    let mut talk = empty();
    large_first(&mut talk, 50);
    let (_, first) = talk.current(TRACK).unwrap();
    assert_eq!(first.facts.lot.len(), 150);
    assert_eq!(first.facts.by_seat.len(), 50);
    assert!(first.facts.by_seat.values().all(|ids| ids.len() == 36));
    for i in 1..=50 {
        let c = code(&talk, i);
        assert_eq!(say(&mut talk, &c, &vote(9, 2), 0).exit(), 0);
    }
    let (_, discussion) = talk.current(TRACK).unwrap();
    let deal = discussion.facts.clone();
    assert_eq!(deal.common.len(), 7);
    assert_eq!(deal.by_seat.len(), 5);
    assert_eq!(
        deal.common,
        deal.lot
            .iter()
            .filter(|id| deal.common.contains(id))
            .copied()
            .collect::<Vec<_>>()
    );
    for (&seat, ids) in &deal.by_seat {
        assert_eq!(ids.len(), 36);
        assert!(ids.starts_with(&deal.common));
        assert!(
            ids.iter()
                .all(|&id| talk.entry(id).unwrap().author() != Author::Seat(seat))
        );
        assert_eq!(ids.iter().copied().collect::<BTreeSet<_>>().len(), 36);
    }
    assert_eq!(
        deal.by_seat
            .values()
            .flatten()
            .copied()
            .collect::<BTreeSet<_>>()
            .len(),
        150
    );
    let mut silent = talk.clone();
    for (&seat, ids) in &deal.by_seat {
        let shown = show(&mut talk, seat, ids.clone());
        assert_eq!(show(&mut talk, seat, ids.clone()), shown);
        let c = code(&talk, seat.get());
        say(&mut talk, &c, "pass", 0);
    }
    for seat in silent.due(TRACK).unwrap().seats {
        let c = code(&silent, seat.get());
        say(&mut silent, &c, "pass", 0);
    }
    for i in 1..=50 {
        for state in [&mut silent, &mut talk] {
            let c = code(state, i);
            say(state, &c, &vote(8, 3), 0);
        }
    }
    assert_eq!(talk.result(TRACK).unwrap().facts_not_shown, 0);
    assert_eq!(silent.result(TRACK).unwrap().facts_not_shown, 150);
}

#[test]
fn an_objection_lot_excludes_the_writer_and_its_fact_goes_to_all_last_voters() {
    use hall_core::entry::Author;
    let mut talk = empty();
    large_first(&mut talk, 13);
    for i in 1..=13 {
        let c = code(&talk, i);
        say(&mut talk, &c, &vote(9, 2), 0);
    }
    let plan = &talk.current(TRACK).unwrap().1;
    let group = plan.eligible.clone();
    let writer = group[0];
    let fact = plan.facts.by_seat[&writer][0];
    assert_ne!(talk.entry(fact).unwrap().author(), Author::Seat(writer));
    let objection = format!("objection --to A --because {fact}\nA toll is missing");
    let c = code(&talk, writer.get());
    assert_eq!(say(&mut talk, &c, &objection, 0).exit(), 2);
    show(&mut talk, writer, vec![fact]);
    let Reply::Saved(objection_id) = say(&mut talk, &c, &objection, 0) else {
        panic!("Objection was not saved");
    };
    for s in &group[1..] {
        let c = code(&talk, s.get());
        say(&mut talk, &c, "pass", 0);
    }
    let (place, second) = talk.current(TRACK).unwrap();
    assert_eq!(place.lap, 2);
    assert_eq!(second.debts.len(), 1);
    let debt = &second.debts[0];
    assert_eq!(debt.objection, objection_id);
    assert_eq!(debt.lot.first(), Some(&debt.seat));
    assert!(!debt.lot.contains(&writer));
    assert_ne!(debt.seat, writer);
    let answer = code(&talk, debt.seat.get());
    assert_eq!(
        say(&mut talk, &answer, "answer --to e1\nWrong target", 0).exit(),
        2
    );
    assert_eq!(
        say(
            &mut talk,
            &answer,
            &format!("answer --to {objection_id}\nA toll applies here"),
            0
        )
        .exit(),
        0
    );
    let (_, last) = talk.current(TRACK).unwrap();
    assert_eq!(last.facts.named, [fact]);
    assert!(
        last.facts
            .by_seat
            .values()
            .all(|ids| ids.contains(&fact) && ids.len() <= 36)
    );
    for s in talk.due(TRACK).unwrap().seats {
        let c = code(&talk, s.get());
        say(&mut talk, &c, &vote(8, 4), 0);
    }
    assert!(talk.result(TRACK).unwrap().open_objections.is_empty());
    replay(&talk);
}

#[test]
fn a_run_budget_does_not_include_a_ruling_that_cannot_open() {
    for (ruling, minutes) in [(false, 74 * 60), (true, 72 * 60 + 516)] {
        let mut talk = empty();
        send(
            &mut talk,
            Input::Open(Open {
                id: id("open"),
                question: "Which path?",
                options: &[],
                seats: 50,
                width: 1,
                ruling,
                groups: 1,
                stay: false,
                again: false,
                door: Door::Terminal,
            }),
            0,
        );
        assert_eq!(
            talk.roster().unwrap().run_limit,
            Duration::from_secs(minutes * 60)
        );
    }
}

#[test]
fn the_order_at_the_last_deadline_cannot_reopen_an_answered_talk() {
    use hall_core::engine::{Control, Refusal};
    let mut talk = empty();
    first(&mut talk, false);
    finish_first(&mut talk);
    for i in [1, 2] {
        let c = code(&talk, i);
        say(&mut talk, &c, &vote(9, 1), 0);
    }
    assert_eq!(
        order(&mut talk, "Other aim", None, Control::Terminal, 600),
        Refusal::Ended(Outcome::Answered).into()
    );
    assert_eq!(talk.newest_order(), 0);
    replay(&talk);
}

#[test]
fn a_repeat_of_join_or_order_keeps_the_first_receipt() {
    use hall_core::engine::{Control, GiveOrder, Refusal};
    let mut talk = empty();
    open(&mut talk, false);
    let join = |family| Input::Join {
        track: TRACK,
        seat: seat(1),
        family: Some(family),
        door: Door::Relay,
    };
    let receipt = send(&mut talk, join("small"), 0);
    let write = |key, text, actor, retire| {
        Input::Order(GiveOrder {
            id: id(key),
            track: TRACK,
            actor,
            text,
            retire,
            from: None,
        })
    };
    let order = send(
        &mut talk,
        write("one", "First order", Control::Terminal, None),
        0,
    );
    assert_eq!(
        send(
            &mut talk,
            write("one", "Competing order", Control::Terminal, None),
            0
        ),
        order
    );
    assert_eq!(
        send(
            &mut talk,
            write("two", "Another order", Control::Lead(Door::Relay), Some(1)),
            0
        ),
        Refusal::Retire.into()
    );
    assert_eq!(
        send(
            &mut talk,
            write("three", "New order", Control::Terminal, Some(1)),
            0
        )
        .exit(),
        0
    );
    assert_eq!(
        talk.orders().map(|(order, _)| order).collect::<Vec<_>>(),
        [2]
    );
    tick(&mut talk, 900);
    assert_eq!(send(&mut talk, join("large"), 0), receipt);
    assert_eq!(
        send(
            &mut talk,
            write("one", "First order", Control::Terminal, None),
            0
        ),
        order
    );
}

#[test]
fn replay_checks_when_a_seat_can_be_silent() {
    use hall_core::engine::{Control, Silent, Stop};
    use hall_core::talk::Saved;

    let mut talk = empty();
    open(&mut talk, false);
    let act = |talk: &Talk, n: u16| {
        let input = Input::Silent(Silent {
            track: TRACK,
            seat: seat(n),
            actor: Control::Terminal,
            at: None,
        });
        decide(talk, input, &env(0)).unwrap().drafts.remove(0)
    };
    let saved = |talk: &Talk, n: u16| {
        let planned = act(talk, n);
        Saved {
            n: planned.n,
            row: planned.draft.row,
            body: None,
        }
    };
    let row = saved(&talk, 1);
    let mut body = row.clone();
    body.body = Some("A note.".into());
    let mut unknown = row.clone();
    unknown.row.action = hall_core::entry::Action::Silent(seat(9));
    let mut place = row.clone();
    place.row.place.lap = 2;
    let mut twice = talk.clone();
    act(&talk, 1).apply(&mut twice).unwrap();
    let mut answered = talk.clone();
    let card = code(&answered, 1);
    say(&mut answered, &card, "pass", 0);
    let mut stopped = talk.clone();
    send(
        &mut stopped,
        Input::Stop(Stop {
            id: id("stop"),
            track: TRACK,
            actor: Control::Terminal,
            reason: None,
        }),
        0,
    );
    rejects_rows(vec![
        ("body on silent", &talk, body),
        ("unknown seat", &talk, unknown),
        ("other round", &talk, place),
        ("silent two times", &twice, row.clone()),
        ("silent after an answer", &answered, row.clone()),
        ("silent after a stop", &stopped, row),
    ]);
}
