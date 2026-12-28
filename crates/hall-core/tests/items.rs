#![allow(clippy::unwrap_used)]

pub mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use hall_core::check::OpenFault;
use hall_core::engine::{Card, Control, Env, Input, Open, Refusal, Reply, Say, Silent, decide};
use hall_core::entry::{Action, Door, Entry, EntryNo, SeatId, TalkId};
use hall_core::format::Format;
use hall_core::integrity::format_sum;
use hall_core::talk::{Act, ApplyError, MAIN, Outcome, Payload, Roster, Talk, apply};
use hall_core::text::{AnswerError, AnswerInput, Fault, OptionId};
use hall_core::view::{Receipt, Request, SeatCard, Viewer, render};
use support::{KEY, Play, replay, rid, seat};

const DECISION: &str = include_str!("../formats/decision.toml");
const REVIEW: &str = include_str!("../formats/review.toml");
const DEBATE: &str = include_str!("../formats/debate.toml");
const FORECAST: &str = include_str!("../formats/forecast.toml");
const RETRO: &str = include_str!("../formats/retro.toml");

fn format(source: &str) -> Format {
    Format::parse(source).unwrap_or_else(|err| panic!("{err}"))
}

fn play(source: &str, seats: u16, seed: u16, options: &[&str]) -> Play {
    Play::open_in(format(source), seats, false, seed, options)
}

fn card(play: &Play, n: u16) -> Card<'_> {
    play.talk.card(MAIN, seat(n), &KEY, false).unwrap()
}

/// The step and its round.
fn at(play: &Play) -> (u16, u16) {
    let (place, _) = play.talk.current(MAIN).unwrap();
    (place.step, place.lap)
}

fn due(play: &Play) -> BTreeSet<u16> {
    let due = play.talk.due(MAIN).unwrap();
    due.seats.into_iter().map(SeatId::get).collect()
}

fn letters(play: &Play) -> Vec<(String, EntryNo)> {
    let (_, plan) = play.talk.current(MAIN).unwrap();
    plan.options
        .iter()
        .map(|line| (line.label.to_string(), line.entry))
        .collect()
}

fn author(play: &Play, id: EntryNo) -> u16 {
    match &play.talk.entry(id).unwrap().row.action {
        Action::Say { key, .. } => key.seat.get(),
        _ => panic!("{id} is no text of a seat"),
    }
}

fn target(play: &Play, id: EntryNo) -> Option<EntryNo> {
    match &play.talk.entry(id).unwrap().row.data.value {
        Payload::Say(Act::Text { target, .. }) => *target,
        _ => panic!("{id} is no text"),
    }
}

/// The seats that defend a position.
fn defenders(play: &Play, letter: &str) -> Vec<u16> {
    let sides = &play.talk.roster().unwrap().sides;
    sides
        .iter()
        .filter(|(_, side)| side.to_string() == letter)
        .map(|(seat, _)| seat.get())
        .collect()
}

fn refuse(play: &mut Play, n: u16, answer: &str, fault: Fault) {
    let code = play.code(n);
    let reply = play.say(&code, answer);
    let expected = Refusal::Answer(AnswerError::Form(fault));
    assert_eq!(reply, Reply::Refused(expected), "{answer}");
}

#[test]
fn open_refuses_numbers_that_do_not_fit_the_format_with_one_reason() {
    let large = REVIEW.replacen("max = 3", "max = 4", 1);
    let seats = |low, high| OpenFault::Seats { low, high };
    let cases: &[(&str, u16, bool, &[&str], OpenFault)] = &[
        (REVIEW, 2, false, &[], seats(3, 14)),
        (REVIEW, 15, false, &[], seats(3, 14)),
        (REVIEW, 5, true, &[], OpenFault::NoRuling),
        (REVIEW, 5, false, &["North"], OpenFault::NoOptions),
        (DEBATE, 4, false, &["North"], OpenFault::FewOptions),
        (
            DEBATE,
            4,
            false,
            &["North", "north."],
            OpenFault::FewOptions,
        ),
        (
            DEBATE,
            4,
            false,
            &["North", "South", "East"],
            OpenFault::ManyOptions { seats: 4, most: 2 },
        ),
        (
            &large,
            14,
            false,
            &[],
            OpenFault::Items {
                seats: 14,
                items: 52,
            },
        ),
    ];
    for &(source, seats, ruling, options, fault) in cases {
        let mut play = Play::open(3, false, 1);
        play.talk = Talk::new(TalkId::parse("t9m1").unwrap(), format(source));
        let reply = play.send(Input::Open(Open {
            id: rid("open"),
            question: "Where does the path go?",
            options,
            seats,
            width: 5,
            ruling,
            groups: 1,
            stay: false,
            again: false,
            door: Door::Terminal,
        }));
        assert_eq!(reply, Reply::Refused(Refusal::Numbers(fault)));
        assert_eq!(reply.exit(), 2);
        assert_eq!(play.talk.entries().count(), 0);
        let receipt = Request::Receipt(Receipt {
            reply,
            word: None,
            submitted_pass: false,
        });
        let output = render(&play.talk, MAIN, Viewer::Person, receipt).unwrap();
        assert_eq!((output.exit, output.text), (2, format!("{fault}\n")));
    }
}

#[test]
fn a_talk_knows_its_largest_number_of_starts_and_its_longest_time() {
    let minutes = |n: u64| Duration::from_secs(n * 60);
    // Each round of a step asks its seats one time. A step with many seats has 3 minutes for each
    // group of 5, if this is longer than the time in the file.
    for (source, seats, ruling, options, starts, time, last) in [
        (REVIEW, 5, false, &[][..], 4 + 1 + 4, 30 + 30 + 15, 0),
        (REVIEW, 14, false, &[], 13 + 1 + 13, 30 + 30 + 15, 0),
        (DEBATE, 4, false, &["North", "South"], 4 * 5, 10 * 5, 0),
        (DECISION, 3, false, &[], 3 * 6, 15 + 15 + 10 * 4, 0),
        (
            DECISION,
            50,
            true,
            &["North", "South"],
            50 + 10 + 50 + 5 * 2 + 50,
            30 + 15 + 30 + 10 * 2 + 30,
            72 * 60,
        ),
    ] {
        let play = Play::open_in(format(source), seats, ruling, 1, options);
        let extent = play.talk.extent().unwrap();
        assert_eq!(extent.starts, starts, "{seats}");
        assert_eq!(extent.time, minutes(time), "{seats}");
        assert_eq!(extent.ruling, minutes(last), "{seats}");
    }
    let review = Play::open_in(format(REVIEW), 5, false, 1, &[]);
    assert_eq!(review.talk.single(), Some(("author", seat(5))));
    let debate = Play::open_in(format(DEBATE), 4, false, 1, &["North", "South"]);
    assert_eq!(debate.talk.single(), None);
}

#[test]
fn a_given_item_has_the_kind_of_the_format_and_takes_a_letter() {
    let mut play = play(DEBATE, 4, 1, &["North", "South"]);
    let kinds: Vec<_> = play
        .talk
        .entries()
        .filter(|row| row.row.data.value == Payload::GivenOption)
        .map(|row| match &row.row.action {
            Action::Record { kind } => kind.as_str(),
            _ => panic!("A given item is a record"),
        })
        .collect();
    assert_eq!(kinds, ["position", "position"]);
    let [(a, north), (b, _)] = letters(&play).try_into().unwrap();
    assert_eq!((a.as_str(), b.as_str()), ("A", "B"));
    for n in 1..=4 {
        play.cast(n, "score A=8 B=3\nNorth is level.");
    }
    refuse(
        &mut play,
        1,
        &format!("claim --to {north}\nNorth is level."),
        Fault::To,
    );
    let [writer, _] = defenders(&play, "A").try_into().unwrap();
    let claim = play.cast(writer, "claim --to A\nNorth is level.");
    assert_eq!(target(&play, claim), Some(north));
    play.pass_due();
    assert_eq!(at(&play), (3, 1));
    // A claim is no item, so it has a number and no letter.
    let other = defenders(&play, "B")[0];
    play.show(other, vec![claim]);
    refuse(
        &mut play,
        other,
        "objection --to A\nThe slope is steep.",
        Fault::To,
    );
    let objection = play.cast(
        other,
        &format!("objection --to {claim}\nThe slope is steep."),
    );
    assert_eq!(target(&play, objection), Some(claim));
    replay(&play.talk);
}

#[test]
fn only_the_seats_of_the_role_write_and_the_last_seat_is_the_author() {
    let mut play = play(REVIEW, 5, 1, &[]);
    let reviewers = BTreeSet::from([1, 2, 3, 4]);
    assert_eq!(due(&play), reviewers);
    assert!(!card(&play, 5).due && card(&play, 5).code.is_none());
    for n in 1..=5 {
        let reply = play.send(Input::Join {
            track: MAIN,
            seat: seat(6 - n),
            family: Some("oak"),
            door: Door::Relay,
        });
        assert!(matches!(reply, Reply::Joined(_)));
    }
    play.cast(1, "finding\nPage 2 has no source.");
    assert!(matches!(play.order(None), Reply::Ordered { .. }));
    assert_eq!(due(&play), BTreeSet::from([2, 3, 4]));
    assert!(matches!(
        play.order(Some("findings")),
        Reply::Ordered { .. }
    ));
    assert_eq!(due(&play), reviewers);
    replay(&play.talk);
}

#[test]
fn the_letters_of_the_items_follow_the_lot_and_not_the_time() {
    let seats = |order: [u16; 4]| {
        let mut play = play(REVIEW, 5, 3, &[]);
        for n in order {
            play.cast(
                n,
                &format!("finding\nPage {n} is old.\n---\nfinding\nPage {n} is long."),
            );
        }
        let items = letters(&play);
        assert_eq!(items.len(), 8);
        items
            .into_iter()
            .map(|(_, id)| author(&play, id))
            .collect::<Vec<_>>()
    };
    let one = seats([1, 2, 3, 4]);
    assert_eq!(one, seats([4, 2, 1, 3]));
    assert!(one.chunks(2).all(|pair| pair[0] == pair[1]));
}

#[test]
fn material_with_any_name_is_on_each_card_and_can_be_named() {
    let mut play = play(RETRO, 3, 1, &[]);
    let events: BTreeSet<_> = (1..=3)
        .map(|n| play.cast(n, &format!("event\nThe build {n} was slow.")))
        .collect();
    assert_eq!(at(&play), (2, 1));
    for n in 1..=3 {
        let shown = card(&play, n).facts.to_vec();
        assert_eq!(shown.len(), 3);
        assert_eq!(shown.into_iter().collect::<BTreeSet<_>>(), events);
    }
    for n in 1..=3 {
        play.cast(n, &format!("action\nCache the build {n}."));
    }
    let event = *events.first().unwrap();
    let (_, action) = letters(&play)[0];
    play.show(1, vec![event, action]);
    let vote = |id| format!("score A=8 B=3 C=1 --because {id}\nIt saves time.");
    refuse(&mut play, 1, &vote(action), Fault::Because);
    play.cast(1, &vote(event));
}

/// The saved rows of a talk in another format, with another width.
fn load(talk: &Talk, format: Format, width: u16) -> Result<Talk, ApplyError> {
    load_with(talk, format, |roster| roster.width = width)
}

/// The saved rows of a talk in another format, with a change of the open row.
fn load_with(
    talk: &Talk,
    format: Format,
    change: impl Fn(&mut Roster),
) -> Result<Talk, ApplyError> {
    let sum = format_sum(format.source().as_bytes());
    let mut loaded = Talk::new(talk.id().clone(), format);
    for saved in talk.entries() {
        let mut row = saved.row.clone();
        if let Payload::Open(roster) = &mut row.data.value {
            roster.format_sum = sum;
            change(roster);
        }
        let entry = Entry {
            row,
            n: saved.n,
            hash: saved.body.as_ref().map(|_| [1; 32]),
            sum: [2; 32],
        };
        apply(&mut loaded, entry, saved.body.clone())?;
    }
    Ok(loaded)
}

#[test]
fn the_width_can_be_larger_than_the_number_of_seats() {
    let talk = play(REVIEW, 14, 1, &[]).talk;
    for (width, expected) in [
        (0, Some(ApplyError::Row)),
        (1, None),
        (50, None),
        (51, Some(ApplyError::Row)),
    ] {
        let loaded = load(&talk, format(REVIEW), width);
        assert_eq!(loaded.err(), expected, "{width}");
    }
}

/// A review of 14 seats in a format that `open` refuses, because a reviewer can write 4 findings.
fn large_review() -> Play {
    let mut play = play(REVIEW, 14, 1, &[]);
    let large = format(&REVIEW.replacen("max = 3", "max = 4", 1));
    play.talk = load(&play.talk, large, 5).unwrap();
    for n in 1..=10 {
        let texts: Vec<_> = (1..=4)
            .map(|i| format!("finding\nPage {i} of part {n} is old."))
            .collect();
        play.cast(n, &texts.join("\n---\n"));
    }
    play.cast(11, "pass");
    play.cast(12, "pass");
    play
}

#[test]
fn forty_items_have_letters_and_one_more_is_an_error() {
    let mut play = large_review();
    let code = play.code(13);
    let last = Say {
        code: &code,
        answer: AnswerInput::Relay("finding\nPage 5 is old."),
        door: Door::Relay,
    };
    let env = Env {
        at: play.wall,
        since_last: Duration::ZERO,
        key: &KEY,
        seed: &[1; 32],
    };
    let refused = decide(&play.talk, Input::Say(last), &env);
    assert_eq!(refused.err(), Some(ApplyError::Rules));
    play.cast(13, "pass");
    let items = letters(&play);
    assert_eq!(items.len(), 40);
    assert_eq!(items[39].0, "AN");
    assert_eq!(OptionId::new(39).unwrap().to_string(), "AN");
}

fn silent(play: &mut Play, n: u16) {
    let reply = play.send(Input::Silent(Silent {
        track: MAIN,
        seat: seat(n),
        actor: Control::Lead(Door::Relay),
        at: None,
    }));
    assert!(matches!(reply, Reply::Saved(_)), "{reply:?}");
}

fn outcome(play: &Play) -> Option<Outcome> {
    play.talk.result(MAIN)?.outcome
}

/// The text and the seat of each debt.
fn debts(play: &Play) -> Vec<(EntryNo, u16)> {
    let (_, plan) = play.talk.current(MAIN).unwrap();
    plan.debts
        .iter()
        .map(|debt| (debt.objection, debt.seat.get()))
        .collect()
}

fn open_texts(play: &Play) -> Vec<EntryNo> {
    play.talk.result(MAIN).unwrap().open_objections.clone()
}

#[test]
fn a_full_review_keeps_each_finding_from_the_text_to_the_result() {
    let mut play = play(REVIEW, 14, 1, &[]);
    for n in 1..=13 {
        let texts: Vec<_> = (1..=3)
            .map(|i| format!("finding\nPart {n}, page {i} has no source."))
            .collect();
        play.cast(n, &texts.join("\n---\n"));
    }
    assert_eq!((at(&play), due(&play)), ((2, 1), BTreeSet::from([14])));
    let items = letters(&play);
    assert_eq!(items.len(), 39);
    assert_eq!((items[0].0.as_str(), items[38].0.as_str()), ("A", "AM"));
    let owed: Vec<_> = items.iter().map(|&(_, id)| (id, 14)).collect();
    assert!(debts(&play) == owed, "Each finding is a debt of the author");
    assert_eq!(card(&play, 14).debts.len(), 39);

    refuse(&mut play, 14, "answer --to A\nIt is right.", Fault::To);
    let answers: Vec<_> = items
        .iter()
        .map(|(_, id)| format!("answer --to {id}\nIt is right."))
        .collect();
    play.cast(14, &answers.join("\n---\n"));
    assert_eq!(at(&play), (3, 1));
    let scores: Vec<_> = items.iter().map(|(name, _)| format!("{name}=4")).collect();
    for n in 1..=13 {
        play.cast(
            n,
            &format!("score {}\nEach one needs a source.", scores.join(" ")),
        );
    }
    let result = play.talk.result(MAIN).unwrap();
    assert_eq!(result.last.as_ref().unwrap().points.len(), 39);
    assert_eq!(result.open_objections.len(), 0);
    let output = render(&play.talk, MAIN, Viewer::Person, Request::ResultDetails(())).unwrap();
    for n in 1..=13 {
        for i in 1..=3 {
            let text = format!("Part {n}, page {i} has");
            let lines = output.text.lines().filter(|line| line.contains(&text));
            assert_eq!(lines.count(), 1, "{text}");
        }
    }
    replay(&play.talk);
}

#[test]
fn a_step_that_finds_nothing_ends_the_talk_with_an_answer() {
    let mut review = play(REVIEW, 5, 1, &[]);
    review.pass_due();
    assert_eq!(
        (at(&review), outcome(&review)),
        ((1, 1), Some(Outcome::Answered))
    );
    assert!(review.talk.result(MAIN).unwrap().last.is_none());
    replay(&review.talk);

    let mut retro = play(RETRO, 3, 1, &[]);
    retro.cast(1, "event\nThe build was slow.");
    retro.pass_due();
    assert_eq!((at(&retro), outcome(&retro)), ((2, 1), None));
    retro.pass_due();
    assert_eq!(
        (at(&retro), outcome(&retro)),
        ((2, 1), Some(Outcome::Answered))
    );

    // Two of four seats are enough, one is not.
    for (passes, expected) in [(2, Outcome::Answered), (1, Outcome::TooFew)] {
        let mut play = play(REVIEW, 5, 1, &[]);
        for n in 1..=passes {
            play.cast(n, "pass");
        }
        for n in passes + 1..=4 {
            silent(&mut play, n);
        }
        assert_eq!(outcome(&play), Some(expected));
    }
}

/// A review of 7 seats with one finding, at the step of the author.
fn answers() -> (Play, EntryNo) {
    let mut play = play(REVIEW, 7, 1, &[]);
    let finding = play.cast(3, "finding\nPage 2 has no source.");
    play.pass_due();
    assert_eq!((at(&play), due(&play)), ((2, 1), BTreeSet::from([7])));
    assert_eq!(debts(&play), [(finding, 7)]);
    (play, finding)
}

#[test]
fn a_review_goes_on_without_its_author() {
    let (start, finding) = answers();
    let mut is_silent = start.clone();
    silent(&mut is_silent, 7);
    let mut is_late = start.clone();
    is_late.send_at(Input::Limit(MAIN), 1800);
    let mut passed = start;
    passed.cast(7, "pass");
    for mut play in [is_silent, is_late, passed] {
        assert_eq!((at(&play), outcome(&play)), ((3, 1), None));
        assert_eq!(due(&play), BTreeSet::from([1, 2, 3, 4, 5, 6]));
        for n in 1..=6 {
            play.cast(n, "score A=8\nThe source is needed.");
        }
        assert_eq!(outcome(&play), Some(Outcome::Answered));
        assert_eq!(open_texts(&play), [finding]);
        replay(&play.talk);
    }
}

#[test]
fn half_of_the_votes_counts_the_seats_that_the_step_asks() {
    // Three is half of the six reviewers, and less than half of the seven seats.
    for (votes, expected) in [(3, Outcome::Answered), (2, Outcome::TooFew)] {
        let (mut play, _) = answers();
        play.cast(7, "pass");
        for n in 1..=votes {
            play.cast(n, "score A=8\nThe source is needed.");
        }
        for n in votes + 1..=6 {
            silent(&mut play, n);
        }
        assert_eq!(outcome(&play), Some(expected), "{votes}");
    }
}

#[test]
fn no_order_changes_the_role_of_a_seat() {
    let (mut play, finding) = answers();
    for from in [None, Some("answers")] {
        assert!(matches!(play.order(from), Reply::Ordered { .. }));
        assert_eq!((at(&play), due(&play)), ((2, 1), BTreeSet::from([7])));
        assert_eq!(debts(&play), [(finding, 7)]);
    }
    play.cast(7, &format!("answer --to {finding}\nIt is right."));
    for from in [None, Some("vote")] {
        assert_eq!(
            (at(&play), due(&play)),
            ((3, 1), BTreeSet::from([1, 2, 3, 4, 5, 6]))
        );
        assert!(matches!(play.order(from), Reply::Ordered { .. }));
    }
    assert!(matches!(play.order(Some("answers")), Reply::Ordered { .. }));
    assert_eq!((at(&play), due(&play)), ((2, 1), BTreeSet::from([7])));
    replay(&play.talk);
}

#[test]
fn equal_findings_are_one_item_and_one_debt() {
    let mut play = play(REVIEW, 4, 1, &[]);
    let one = play.cast(1, "finding\nPage 2 has no source.");
    let two = play.cast(2, "finding\npage 2 has  no source");
    play.cast(3, "pass");
    let (first, other) = match letters(&play).as_slice() {
        [(name, id)] if name == "A" && *id == one => (one, two),
        [(name, id)] if name == "A" && *id == two => (two, one),
        items => panic!("{items:?}"),
    };
    assert_eq!(debts(&play), [(first, 4)]);
    // With no answer, the first text stands for both.
    let mut open = play.clone();
    open.cast(4, "pass");
    for n in 1..=3 {
        open.cast(n, "score A=8\nThe source is needed.");
    }
    assert_eq!(open_texts(&open), [first]);
    refuse(
        &mut play,
        4,
        &format!("answer --to {other}\nIt is right."),
        Fault::To,
    );
    play.cast(4, &format!("answer --to {first}\nIt is right."));
    for n in 1..=3 {
        play.cast(n, "score A=8\nThe source is needed.");
    }
    assert_eq!(open_texts(&play), []);
    replay(&play.talk);
}

#[test]
fn an_objection_to_an_equal_claim_goes_to_the_author_of_the_first_one() {
    let mut play = play(DEBATE, 4, 1, &["North", "South"]);
    for n in 1..=4 {
        play.cast(n, "score A=8 B=3\nNorth is level.");
    }
    let [one, two] = defenders(&play, "A").try_into().unwrap();
    let [three, four] = defenders(&play, "B").try_into().unwrap();
    let north = play.cast(one, "claim --to A\nIt is cheap.");
    let same = play.cast(two, "claim --to A\nIt is cheap.");
    let south = play.cast(three, "claim --to B\nIt is cheap.");
    play.pass_due();
    assert_eq!(at(&play), (3, 1));
    play.show(four, vec![north, same, south]);
    let texts = format!(
        "objection --to {same}\nThe gate costs money.\n---\nobjection --to {south}\nThe bridge costs money."
    );
    let first = play.cast(four, &texts);
    let second = EntryNo::new(first.get() + 1).unwrap();
    assert_eq!(target(&play, first), Some(north));
    // The same words for another position are another claim.
    assert_eq!(target(&play, second), Some(south));
    play.pass_due();
    assert_eq!(at(&play), (3, 2));
    assert_eq!(debts(&play), [(first, one), (second, three)]);
    assert_eq!(due(&play), BTreeSet::from([one, three]));
    replay(&play.talk);
}

#[test]
fn an_objection_that_no_seat_can_answer_stays_open() {
    // Two given options leave one seat of three in the discussion.
    let source = DECISION.replacen("member:panel", "member:3", 1);
    let mut play = play(&source, 3, 1, &["North", "South"]);
    play.cast(1, "fact\nThe map shows a gate.");
    play.pass_due();
    play.pass_due();
    for n in 1..=3 {
        play.cast(n, "score A=8 B=3\nNorth is level.");
    }
    let [only] = due(&play)
        .into_iter()
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let objection = play.cast(only, "objection --to A\nThe slope is steep.");
    assert_eq!((at(&play), outcome(&play)), ((5, 1), None));
    for n in 1..=3 {
        play.cast(n, "score A=8 B=3\nNorth is level.");
    }
    assert_eq!(open_texts(&play), [objection]);
    replay(&play.talk);
}

#[test]
fn equal_findings_at_the_top_are_no_tie() {
    let mut play = play(REVIEW, 4, 1, &[]);
    play.cast(1, "finding\nPage 2 has no source.");
    play.cast(2, "finding\nPage 5 is old.");
    play.pass_due();
    play.pass_due();
    assert_eq!(at(&play), (3, 1));
    for n in 1..=3 {
        play.cast(n, "score A=8 B=8\nBoth are heavy.");
    }
    assert_eq!(outcome(&play), Some(Outcome::Answered));
    let last = play.talk.result(MAIN).unwrap().last.as_ref().unwrap();
    // Each finding counts for itself, so none is at the top.
    assert_eq!((last.top.len(), last.against.is_none()), (0, true));
    let output = render(&play.talk, MAIN, Viewer::Person, Request::ResultDetails(())).unwrap();
    let votes = "\nVOTES, average points, best first\nFinding   Last vote\nA              8.00\nB              8.00\nBallots           3\n\n";
    assert!(output.text.contains(votes), "{}", output.text);
    let text = output.text.to_lowercase();
    assert!(!text.contains(" top"), "{text}");
    replay(&play.talk);
}

/// A forecast after its first vote. Each seat gives a number, and the reason is the name of the seat.
fn forecast(first: &[u64]) -> (Play, Vec<EntryNo>) {
    let seats = u16::try_from(first.len()).unwrap();
    let mut play = play(FORECAST, seats, 1, &[]);
    play.cast(1, "fact\nOne file took a day.");
    play.pass_due();
    let ids = numbers(&mut play, first);
    (play, ids)
}

fn numbers(play: &mut Play, values: &[u64]) -> Vec<EntryNo> {
    (1..)
        .zip(values)
        .map(|(n, value)| play.cast(n, &format!("number {value}\nSeat {n} says why.")))
        .collect()
}

fn text(play: &Play, request: Request<'_>) -> String {
    render(&play.talk, MAIN, Viewer::Person, request)
        .unwrap()
        .text
}

#[test]
fn a_forecast_shows_the_middle_the_half_and_the_reasons_for_both_ends() {
    let (mut play, first) = forecast(&[14, 3, 40, 8, 5]);
    play.pass_due();
    assert_eq!(at(&play), (4, 1));
    let last = numbers(&mut play, &[15, 3, 21, 9, 12]);
    assert_eq!(outcome(&play), Some(Outcome::Answered));
    // First: 3, 5, 8, 14, 40. Last: 3, 9, 12, 15, 21.
    let lines = "\nNUMBERS\nFirst vote: middle number 8. At least half of the numbers are from 5 to 14. All are from 3 to 40. Ballots: 5.\nLast vote: middle number 12. At least half of the numbers are from 9 to 15. All are from 3 to 21. Ballots: 5.\n";
    let result = text(&play, Request::ResultDetails(()));
    assert!(
        result.contains("\nSUMMARY\nMiddle number of the last vote: 12.\n"),
        "{result}"
    );
    assert!(result.contains(lines), "{result}");
    let ends = format!(
        "\nLOWEST NUMBER, 3\n{} s2 | Seat 2 says why.\n\nHIGHEST NUMBER, 21\n{} s3 | Seat 3 says why.\n",
        last[1], last[2]
    );
    assert!(result.contains(&ends), "{result}");
    let why = text(&play, Request::Why(None));
    assert!(why.contains(lines.trim_start()), "{why}");
    for (n, before, after) in [(1, 14, 15), (3, 40, 21), (4, 8, 9), (5, 5, 12)] {
        let line = format!(
            "\ns{n} changed its number: {before} ({}) to {after} ({}).\n",
            first[n - 1],
            last[n - 1]
        );
        assert!(why.contains(&line), "{line}{why}");
    }
    assert_eq!(why.matches(" changed its number: ").count(), 4);
    replay(&play.talk);
}

#[test]
fn an_even_forecast_shows_the_point_between_the_two_middle_numbers() {
    let (mut play, _) = forecast(&[6; 6]);
    play.pass_due();
    let mut same = play.clone();
    // 3, 9, 12, 15, 21, 30
    numbers(&mut play, &[15, 3, 21, 9, 12, 30]);
    let last = play.talk.result(MAIN).unwrap().last.as_ref().unwrap();
    assert_eq!(last.spread.unwrap().middle, (12, 15));
    let result = text(&play, Request::ResultDetails(()));
    let line = "\nLast vote: middle number 13.5. At least half of the numbers are from 9 to 21. All are from 3 to 30. Ballots: 6.\n";
    assert!(result.contains(line), "{result}");

    // Equal numbers have no two ends to explain.
    numbers(&mut same, &[6; 6]);
    let result = text(&same, Request::ResultDetails(()));
    assert!(
        result.contains("\nMiddle number of the last vote: 6.\n"),
        "{result}"
    );
    assert!(!result.contains("EST NUMBER"), "{result}");
    let why = text(&same, Request::Why(None));
    assert!(why.contains("\nNo seat changed its number.\n"), "{why}");
}

#[test]
fn a_forecast_with_too_few_last_votes_has_no_middle_number() {
    let (mut play, _) = forecast(&[14, 3, 40, 8, 5]);
    play.pass_due();
    numbers(&mut play, &[15, 3]);
    // Also a vote that goes on with too few ballots names no outcome from them.
    let stop = "need = \"half\", limit = \"10m\", short = \"stop\"";
    let go_on = stop.replace("stop", "go_on");
    assert_eq!(FORECAST.matches(stop).count(), 1);
    let mut other = play.clone();
    other.talk = load(&play.talk, format(&FORECAST.replace(stop, &go_on)), 5).unwrap();
    for play in [&mut play, &mut other] {
        for n in 3..=5 {
            silent(play, n);
        }
        assert_eq!(outcome(play), Some(Outcome::TooFew));
    }
    let result = text(&play, Request::ResultDetails(()));
    assert!(
        result.contains("\nThe last vote has no middle number.\n"),
        "{result}"
    );
    assert!(
        result.contains("\nLast vote: no middle number. Ballots: 2.\n"),
        "{result}"
    );
    assert!(!result.contains("EST NUMBER"), "{result}");
    replay(&play.talk);
}

fn relay_card(play: &Play, n: u16) -> String {
    let card = Request::RelayCard(SeatCard {
        seat: seat(n),
        key: &KEY,
        wait: false,
        elapsed: Duration::ZERO,
    });
    render(&play.talk, MAIN, Viewer::Seat(seat(n)), card)
        .unwrap()
        .text
}

/// Each seat votes for the first position.
fn vote_for_a(play: &mut Play, seats: u16, options: usize) {
    let zeros: Vec<_> = (1..options)
        .map(|i| format!(" {}=0", OptionId::new(i).unwrap()))
        .collect();
    for n in 1..=seats {
        play.cast(n, &format!("score A=8{}\nIt is level.", zeros.concat()));
    }
}

#[test]
fn each_position_has_two_defenders_and_no_seat_defends_another_one() {
    const NAMES: [&str; 6] = ["North", "South", "East", "West", "Hill", "Lake"];
    for seats in 4..=12 {
        for count in 2..=usize::from(seats) / 2 {
            let mut play = play(DEBATE, seats, seats, &NAMES[..count]);
            for n in 1..=seats {
                assert!(!relay_card(&play, n).contains("You defend"));
            }
            vote_for_a(&mut play, seats, count);
            assert_eq!(at(&play), (2, 1));
            let mut found = 0;
            for i in 0..count {
                let letter = OptionId::new(i).unwrap().to_string();
                let own = defenders(&play, &letter);
                assert!(own.len() >= 2, "{seats} {count} {letter}: {own:?}");
                found += own.len();
                for n in own {
                    let card = relay_card(&play, n);
                    let start = format!("You are seat s{n}. You defend position {letter}.\n");
                    let form = format!("\nclaim --to {letter}\nyour text, ");
                    assert!(card.contains(&start) && card.contains(&form), "{card}");
                    for other in (0..count).filter(|&other| other != i) {
                        let other = OptionId::new(other).unwrap();
                        let claim = format!("claim --to {other}\nIt is cheap.");
                        refuse(&mut play, n, &claim, Fault::To);
                    }
                    let wrong = Reply::Refused(Refusal::Answer(AnswerError::Form(Fault::To)));
                    let viewer = Viewer::Seat(seat(n));
                    let receipt = render(&play.talk, MAIN, viewer, Request::RelayReceipt(wrong));
                    let text = receipt.unwrap().text;
                    let line = text.lines().last().unwrap();
                    assert_eq!(line, format!("claim --to {letter}"));
                    let mut play = play.clone();
                    play.cast(n, &format!("{line}\nIt is cheap."));
                }
            }
            assert_eq!(found, usize::from(seats));
        }
    }
}

#[test]
fn the_example_of_an_objection_names_a_claim_for_another_position() {
    for seed in 1..=8 {
        let mut play = play(DEBATE, 6, seed, &["North", "South"]);
        vote_for_a(&mut play, 6, 2);
        for letter in ["A", "B"] {
            for n in defenders(&play, letter) {
                play.cast(n, &format!("claim --to {letter}\nReason {n}."));
            }
        }
        for (own, other) in [("A", "B"), ("B", "A")] {
            for n in defenders(&play, own) {
                let card = relay_card(&play, n);
                let (_, id) = card.split_once("is one claim, for example ").unwrap();
                let id = id.split('.').next().unwrap();
                assert!(
                    card.contains(&format!("CLAIM {id} to {other}\n")),
                    "s{n}: {card}"
                );
            }
        }
    }
}

#[test]
fn equal_positions_get_no_defenders_of_their_own() {
    let options = ["North", "South", "north."];
    let play = play(DEBATE, 7, 1, &options);
    let counts = ["A", "B", "C"].map(|letter| defenders(&play, letter).len());
    assert_eq!(counts, [4, 3, 0]);
}

#[test]
fn the_lot_deals_the_positions() {
    let sides = |seed| defenders(&play(DEBATE, 12, seed, &["North", "South"]), "A");
    let all: BTreeSet<_> = (1..=8).map(sides).collect();
    assert!(all.len() > 4, "{all:?}");
}

#[test]
fn no_join_order_or_restart_changes_the_position_of_a_seat() {
    let mut play = play(DEBATE, 7, 3, &["North", "South", "East"]);
    let sides = play.talk.roster().unwrap().sides.clone();
    let has_same_sides = |play: &Play| {
        assert!(play.talk.roster().unwrap().sides == sides);
        for (n, side) in &sides {
            let form = format!("\nclaim --to {side}\n");
            let card = relay_card(play, n.get());
            assert!(card.contains(&form), "{form}{card}");
        }
    };
    for n in (1..=7).rev() {
        let reply = play.send(Input::Join {
            track: MAIN,
            seat: seat(n),
            family: Some("oak"),
            door: Door::Relay,
        });
        assert!(matches!(reply, Reply::Joined(_)));
    }
    vote_for_a(&mut play, 7, 3);
    has_same_sides(&play);
    // Such an order starts the vote again.
    assert!(matches!(play.order(None), Reply::Ordered { .. }));
    assert_eq!(at(&play), (1, 1));
    vote_for_a(&mut play, 7, 3);
    has_same_sides(&play);
    for (n, side) in &sides {
        play.cast(n.get(), &format!("claim --to {side}\nIt is cheap."));
    }
    assert_eq!(at(&play), (3, 1));
    let card = relay_card(&play, 1);
    let start = format!(
        "You are seat s1. You defend position {}.\n",
        sides[&seat(1)]
    );
    assert!(card.contains(&start), "{card}");
    assert!(matches!(play.order(Some("claims")), Reply::Ordered { .. }));
    has_same_sides(&play);
    assert!(matches!(
        play.order(Some("first_vote")),
        Reply::Ordered { .. }
    ));
    vote_for_a(&mut play, 7, 3);
    has_same_sides(&play);
    play.pass_due();
    play.pass_due();
    assert_eq!(at(&play), (4, 1));
    assert!(!relay_card(&play, 1).contains("You defend"));
    replay(&play.talk);
}

#[test]
fn a_saved_talk_has_positions_only_if_its_format_deals_them() {
    let debate = play(DEBATE, 4, 1, &["North", "South"]).talk;
    let sides = debate.roster().unwrap().sides.clone();
    let loaded = |talk: &Talk, sides: &BTreeMap<_, _>| {
        let change = |roster: &mut Roster| roster.sides.clone_from(sides);
        load_with(talk, talk.format().clone(), change).err()
    };
    let refused = Some(ApplyError::Row);
    assert_eq!(loaded(&debate, &sides), None);
    assert_eq!(loaded(&debate, &BTreeMap::new()), refused);
    let mut incomplete = sides.clone();
    let side = incomplete.remove(&seat(1)).unwrap();
    assert_eq!(loaded(&debate, &incomplete), refused);
    let other = *sides.values().find(|&&id| id != side).unwrap();
    incomplete.insert(seat(1), other);
    assert_eq!(loaded(&debate, &incomplete), refused);
    let mut unknown = sides.clone();
    for label in unknown.values_mut().filter(|label| **label == side) {
        *label = OptionId::new(2).unwrap();
    }
    assert_eq!(loaded(&debate, &unknown), refused);
    let stranger = BTreeMap::from([(seat(5), OptionId::new(0).unwrap())]);
    assert_eq!(loaded(&debate, &stranger), refused);
    let decision = Play::open(4, false, 1).talk;
    assert_eq!(loaded(&decision, &BTreeMap::new()), None);
    assert_eq!(loaded(&decision, &sides), refused);
}
