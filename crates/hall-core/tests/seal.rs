#![allow(clippy::unwrap_used)]

pub mod answers;
mod support;

use std::collections::BTreeSet;
use std::time::Duration;

use answers::{Words, answer, read};
use hall_core::engine::{Control, GiveOrder, Input, Planned, Refusal, Reply, Rule, Silent, Stop};
use hall_core::entry::{Door, Draft, EntryNo, SeatId};
use hall_core::format::{Format, StepKind};
use hall_core::talk::{MAIN, Outcome, Talk};
use hall_core::text::{AnswerError, Fault, Join, OptionId};
use hall_core::view::{
    CliCard, Data, Output, ReadEntry, Receipt, Request, ResultForm, Same, SeatCard, ViewError,
    ViewKind, Viewer, render,
};
use support::{KEY, Play, replay, rid, seat};

const WORD: &str = "t9m1-seat-word";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Batch {
    Facts,
    Option,
    First,
    Last,
    NewLast,
}

#[derive(Clone, Copy, Debug)]
enum Stage {
    Fact,
    Option,
    First,
    Object,
    Answer,
    Last,
    Ruling,
    Restart,
    Ruled,
    StoppedFact,
    StoppedVote,
}

#[derive(Clone, Copy)]
enum Access {
    No,
    Own,
    All,
}

use Access::{All, No, Own};
use Batch::{Facts, First, Last, NewLast, Option as Options};

// Each row says who can see each batch, regardless of the view.
const ACCESS: [[Access; 5]; 11] = [
    // Facts  Options First Last  New last
    [Own, No, No, No, No],     // Fact
    [All, Own, No, No, No],    // Option
    [All, All, Own, No, No],   // First
    [All, All, Own, No, No],   // Object
    [All, All, Own, No, No],   // Answer
    [All, All, Own, Own, No],  // Last
    [All, All, All, All, No],  // Ruling
    [All, All, No, No, Own],   // Restart at last
    [All, All, All, All, All], // Ruled after restart
    [Own, No, No, No, No],     // Stop before fact close
    [All, All, All, No, No],   // Stop before first close
];

struct Sample {
    batch: Batch,
    author: SeatId,
    id: EntryNo,
    marker: String,
    ballot: Option<Ballot>,
}

struct Ballot {
    scores: [u8; 3],
    citations: String,
}

#[derive(Clone, Copy)]
enum Seen {
    None,
    Body,
    Score,
    Both,
}

impl Stage {
    fn allows(self, sample: &Sample, viewer: Viewer) -> bool {
        match ACCESS[self as usize][sample.batch as usize] {
            No => false,
            Own => viewer == Viewer::Seat(sample.author),
            All => true,
        }
    }

    fn on_card(self, sample: &Sample, viewer: Viewer) -> Seen {
        match (self, sample.batch) {
            (
                Self::Option
                | Self::First
                | Self::Object
                | Self::Last
                | Self::Restart
                | Self::StoppedVote,
                Facts,
            )
            | (
                Self::First
                | Self::Object
                | Self::Answer
                | Self::Last
                | Self::Restart
                | Self::StoppedVote,
                Options,
            ) => Seen::Body,
            (Self::Answer, Facts) if viewer == Viewer::Seat(seat(1)) => Seen::Body,
            (Self::Last, First) if viewer == Viewer::Seat(sample.author) => Seen::Both,
            _ => Seen::None,
        }
    }
}

fn join() -> [Join; 1] {
    [Join::parse("A=B").unwrap()]
}

fn same(joins: &[Join], form: ResultForm) -> Request<'_> {
    Request::ResultSame(Same { joins, form })
}

fn has_citations(text: &str, citations: &str) -> bool {
    let phrase = format!(", because {citations}");
    text.match_indices(&phrase).any(|(i, _)| {
        matches!(
            text.as_bytes().get(i + phrase.len()),
            None | Some(b'\n' | b'.')
        )
    })
}

fn examine(text: &str, sample: &Sample, seen: Seen, stage: Stage, view: ViewKind) {
    assert_eq!(
        text.contains(&sample.marker),
        matches!(seen, Seen::Body | Seen::Both),
        "Body: {stage:?} {view:?} {}",
        sample.id,
    );
    if let Some(ballot) = &sample.ballot {
        let score = matches!(seen, Seen::Score | Seen::Both);
        for (label, value) in ['A', 'B', 'C'].into_iter().zip(ballot.scores) {
            let prefix = format!("{label}={value}");
            let present = text.match_indices(&prefix).any(|(i, _)| {
                !text
                    .as_bytes()
                    .get(i + prefix.len())
                    .is_some_and(u8::is_ascii_digit)
            });
            assert_eq!(present, score, "Score: {stage:?} {view:?} {}", sample.id);
        }
        assert_eq!(
            has_citations(text, &ballot.citations),
            score,
            "Citations: {stage:?} {view:?} {}",
            sample.id
        );
    }
}

fn examine_counts(out: &Output, stage: Stage, kind: ViewKind, samples: &[Sample]) {
    // These are the only results in the fixture. Stop releases history, not an unclosed tally.
    let expected = match stage {
        Stage::Ruling => [Some((First, [6, 24, 18])), Some((Last, [15, 15, 18]))],
        Stage::Ruled => [None, Some((NewLast, [24, 6, 9]))],
        _ => [None, None],
    };
    let summary = matches!(
        kind,
        ViewKind::ResultDetails | ViewKind::ResultJson | ViewKind::Why
    );
    // The short result has the points in one line, and a join has its own lines.
    let has_points = matches!(stage, Stage::Ruling | Stage::Ruled);
    assert_eq!(
        out.text.contains("Best: "),
        matches!(
            kind,
            ViewKind::Result | ViewKind::ResultPerson | ViewKind::ResultSame
        ) && has_points,
        "Points: {stage:?} {kind:?}"
    );
    for part in ["A=B: ", "Count with the join: ", "op with the join: "] {
        assert_eq!(
            out.text.contains(part),
            kind == ViewKind::ResultSame && has_points,
            "Join: {stage:?} {kind:?}"
        );
    }
    for (title, tally) in ["First vote", "Last vote"].into_iter().zip(expected) {
        assert_eq!(
            out.text.contains(title),
            summary && tally.is_some(),
            "Tally: {stage:?} {kind:?}"
        );
    }
    let point_lines = out
        .text
        .lines()
        .filter(|line| {
            ["A  ", "B  ", "C  "]
                .iter()
                .any(|label| line.starts_with(label))
                && !line.contains(" | ")
        })
        .count();
    assert_eq!(
        point_lines,
        if summary {
            3 * usize::from(expected.iter().any(Option::is_some))
        } else {
            0
        }
    );

    // There is no JSON serializer in the lock file. Check all fields that can hold vote data.
    match (kind, &out.data) {
        (ViewKind::ResultJson, Some(Data::Result(data))) => {
            assert_eq!(
                data.ready,
                matches!(
                    stage,
                    Stage::Ruling | Stage::Ruled | Stage::StoppedFact | Stage::StoppedVote
                )
            );
            assert_eq!(
                data.outcome,
                match stage {
                    Stage::StoppedFact | Stage::StoppedVote => Some(Outcome::Stopped),
                    Stage::Ruled => Some(Outcome::Ruled),
                    _ => None,
                }
            );
            for (tally, want) in [&data.first, &data.last].into_iter().zip(expected) {
                if let Some((batch, sums)) = want {
                    let tally = tally.as_ref().unwrap();
                    let ids: Vec<_> = samples
                        .iter()
                        .filter(|s| s.batch == batch)
                        .map(|s| s.id)
                        .collect();
                    assert_eq!(tally.counted, ids);
                    assert_eq!(tally.points.iter().map(|p| p.sum).collect::<Vec<_>>(), sums);
                    let top = if batch == First {
                        "B"
                    } else if batch == Last {
                        "C"
                    } else {
                        "A"
                    };
                    assert_eq!(tally.top, [OptionId::parse(top).unwrap()]);
                    if batch == Last {
                        let against = tally.against.as_ref().unwrap();
                        assert_eq!(against.ballots, [ids[2]]);
                        assert_eq!(against.option, OptionId::parse("A").unwrap());
                        assert_eq!(against.fact, Some(samples[1].id));
                    } else {
                        assert!(tally.against.is_none());
                    }
                } else {
                    assert!(tally.is_none(), "Sealed tally: {stage:?}");
                }
            }
            let minority = data.against_text.as_deref().unwrap_or("");
            let reason = data.ruling_reason.as_deref().unwrap_or("");
            for (i, sample) in samples.iter().enumerate() {
                let seen = if matches!(stage, Stage::Ruling) && i == 1 {
                    Seen::Body
                } else {
                    Seen::None
                };
                examine(minority, sample, seen, stage, kind);
                examine(reason, sample, Seen::None, stage, kind);
            }
            assert_eq!(data.against_text.is_some(), matches!(stage, Stage::Ruling));
            assert_eq!(data.ruling_reason.is_some(), matches!(stage, Stage::Ruled));
            assert_eq!(data.ruling.is_some(), matches!(stage, Stage::Ruled));
            for sample in samples {
                let shows_options = sample.batch == Options
                    && matches!(stage, Stage::Ruling | Stage::Ruled | Stage::StoppedVote);
                assert_eq!(
                    data.options.iter().any(|line| line.entry == sample.id),
                    shows_options,
                    "Option: {stage:?}"
                );
                for line in &data.options {
                    let seen = if shows_options && line.entry == sample.id {
                        Seen::Body
                    } else {
                        Seen::None
                    };
                    examine(&line.text, sample, seen, stage, kind);
                }
                for line in &data.open_objection_texts {
                    assert_ne!(line.entry, sample.id);
                    examine(&line.text, sample, Seen::None, stage, kind);
                }
                assert!(!data.open_objections.contains(&sample.id));
                examine(&data.next, sample, Seen::None, stage, kind);
                examine(&data.talk, sample, Seen::None, stage, kind);
            }
        }
        (ViewKind::DueJson, Some(Data::Due(data))) => {
            for round in &data.no_answer {
                assert!(round.step < data.step, "Open step: {stage:?}");
            }
            for sample in samples {
                examine(&data.talk, sample, Seen::None, stage, kind);
                examine(&data.next, sample, Seen::None, stage, kind);
            }
        }
        (_, None) => assert!(!matches!(kind, ViewKind::DueJson | ViewKind::ResultJson)),
        _ => panic!("Unexpected data: {stage:?} {kind:?}"),
    }
}

fn check(talk: &Talk, stage: Stage, samples: &[Sample], refusal: Reply) {
    let viewers = [
        Viewer::Seat(seat(1)),
        Viewer::Seat(seat(2)),
        Viewer::Seat(seat(3)),
        Viewer::Person,
        Viewer::Lead,
    ];
    for viewer in viewers {
        let seat = match viewer {
            Viewer::Seat(s) => s,
            Viewer::Person | Viewer::Lead => seat(1),
        };
        let seat_card = || SeatCard {
            seat,
            key: &KEY,
            wait: false,
            elapsed: Duration::ZERO,
        };
        let cli = |page| CliCard {
            seat: seat_card(),
            word: WORD,
            end: "endword",
            page,
        };
        let receipt = |reply, submitted_pass| {
            Request::Receipt(Receipt {
                reply,
                submitted_pass,
                word: Some(WORD),
            })
        };
        let joins = join();
        for &kind in ViewKind::ALL {
            let reqs: Vec<_> = match kind {
                ViewKind::CliCard => vec![(Request::CliCard(cli(1)), None)],
                ViewKind::RelayCard => vec![(Request::RelayCard(seat_card()), None)],
                ViewKind::ReadPage => vec![
                    (Request::ReadPage(cli(1)), None),
                    (Request::ReadPage(cli(2)), None),
                ],
                ViewKind::ReadEntry => samples
                    .iter()
                    .map(|s| {
                        (
                            Request::ReadEntry(ReadEntry {
                                id: s.id,
                                word: WORD,
                            }),
                            Some(s.id),
                        )
                    })
                    .collect(),
                ViewKind::Receipt => samples
                    .iter()
                    .flat_map(|s| {
                        [
                            (receipt(Reply::Saved(s.id), false), Some(s.id)),
                            (receipt(Reply::Saved(s.id), true), None),
                        ]
                    })
                    .chain([refusal, WRONG_ANSWER].map(|reply| (receipt(reply, false), None)))
                    .collect(),
                ViewKind::RelayReceipt => samples
                    .iter()
                    .map(|s| Reply::Saved(s.id))
                    .chain([refusal, WRONG_ANSWER])
                    .map(|reply| (Request::RelayReceipt(reply), None))
                    .collect(),
                ViewKind::Due => vec![(Request::Due(()), None)],
                ViewKind::DueJson => vec![(Request::DueJson(()), None)],
                ViewKind::Watch => vec![(Request::Watch(Duration::ZERO), None)],
                ViewKind::Result => vec![(Request::Result(()), None)],
                ViewKind::ResultPerson => vec![(Request::ResultPerson(()), None)],
                ViewKind::ResultDetails => vec![(Request::ResultDetails(()), None)],
                ViewKind::ResultJson => vec![(Request::ResultJson(()), None)],
                ViewKind::ResultSame => vec![(same(&joins, ResultForm::Short), None)],
                ViewKind::Why => std::iter::once((Request::Why(None), None))
                    .chain(
                        samples
                            .iter()
                            .map(|s| (Request::Why(Some(s.id)), Some(s.id))),
                    )
                    .collect(),
            };
            for (request, target) in reqs {
                let is_card = matches!(
                    kind,
                    ViewKind::CliCard | ViewKind::ReadPage | ViewKind::RelayCard
                );
                let missing_page = matches!(&request, Request::ReadPage(card) if card.page == 2);
                let not_a_seat = !matches!(viewer, Viewer::Seat(_));
                let result = render(talk, MAIN, viewer, request);
                if is_card && not_a_seat {
                    assert!(matches!(result, Err(ViewError::Row)));
                    continue;
                }
                let out = result.unwrap();
                if missing_page {
                    assert_eq!(out.exit, 2);
                }
                let whole_why = kind == ViewKind::Why && target.is_none();
                if kind != ViewKind::Why || whole_why {
                    examine_counts(&out, stage, kind, samples);
                }
                for (i, sample) in samples.iter().enumerate() {
                    let this = target == Some(sample.id);
                    let allowed = stage.allows(sample, viewer);
                    let superseded = matches!(stage, Stage::Restart | Stage::Ruled)
                        && matches!(sample.batch, First | Last);
                    let seen = match kind {
                        ViewKind::Why if allowed && (this || whole_why) => Seen::Both,
                        ViewKind::ReadEntry if this && allowed && !not_a_seat && !superseded => {
                            Seen::Both
                        }
                        ViewKind::Receipt if this && allowed => Seen::Score,
                        ViewKind::CliCard | ViewKind::ReadPage | ViewKind::RelayCard
                            if !missing_page =>
                        {
                            stage.on_card(sample, viewer)
                        }
                        ViewKind::Result
                        | ViewKind::ResultPerson
                        | ViewKind::ResultDetails
                        | ViewKind::ResultJson
                        | ViewKind::ResultSame
                            if i == 1 && matches!(stage, Stage::Ruling) =>
                        {
                            Seen::Body
                        }
                        // The short result shows the option at the top.
                        ViewKind::Result | ViewKind::ResultPerson | ViewKind::ResultSame
                            if sample.batch == Options && matches!(stage, Stage::Ruling) =>
                        {
                            Seen::Body
                        }
                        // The long one shows each option.
                        ViewKind::ResultDetails | ViewKind::ResultJson
                            if sample.batch == Options
                                && allowed
                                && matches!(
                                    stage,
                                    Stage::Ruling | Stage::Ruled | Stage::StoppedVote
                                ) =>
                        {
                            Seen::Body
                        }
                        _ => Seen::None,
                    };
                    examine(&out.text, sample, seen, stage, kind);
                    if let Some(page) = &out.page {
                        assert!(
                            !page.shown.ids.contains(&sample.id)
                                || matches!(seen, Seen::Body | Seen::Both),
                            "Page ID: {stage:?} {kind:?} {}",
                            sample.id,
                        );
                    }
                }
            }
        }
    }
    replay(talk);
}

fn collect(play: &mut Play, samples: &mut Vec<Sample>, n: u16, batch: Batch, kind: &str) {
    let marker = format!("Quartz{kind}Seat{n}End");
    let id = play.cast(n, &format!("{kind}\n{marker}"));
    samples.push(Sample {
        batch,
        author: seat(n),
        id,
        marker,
        ballot: None,
    });
}

fn vote(play: &mut Play, samples: &mut Vec<Sample>, n: u16, index: u8, batch: Batch) {
    const CITES: [&[usize]; 9] = [
        &[0, 1],
        &[0, 2],
        &[1, 0],
        &[1, 2],
        &[2, 0],
        &[2, 1],
        &[0, 1, 2],
        &[1, 2, 0],
        &[2, 0, 1],
    ];
    let ids: Vec<_> = CITES[usize::from(index)]
        .iter()
        .map(|&i| samples[i].id)
        .collect();
    let cites = ids.iter().map(ToString::to_string).collect::<Vec<_>>();
    play.show(n, ids);
    let scores = [1 + index, 9 - index, (index + 4) % 9 + 1];
    let [a, b, c] = scores;
    let marker = format!("QuartzReason{index}End");
    let id = play.cast(
        n,
        &format!(
            "score A={a} B={b} C={c} --because {}\n{marker}",
            cites.join(",")
        ),
    );
    samples.push(Sample {
        batch,
        author: seat(n),
        id,
        marker,
        ballot: Some(Ballot {
            scores,
            citations: cites.join(", "),
        }),
    });
}

fn stop(play: &mut Play) {
    assert_eq!(
        play.send(Input::Stop(Stop {
            id: rid("stop"),
            track: MAIN,
            actor: Control::Terminal,
            reason: None
        }))
        .exit(),
        0
    );
}

const BAD_CODE: Reply = Reply::Refused(Refusal::Code);
const WRONG_ANSWER: Reply = Reply::Refused(Refusal::Answer(AnswerError::Form(Fault::Word)));

#[test]
fn every_view_keeps_each_batch_sealed_until_its_release() {
    let mut play = Play::open(3, true, 27);
    let mut samples = Vec::new();
    collect(&mut play, &mut samples, 1, Facts, "fact");
    check(&play.talk, Stage::Fact, &samples, BAD_CODE);
    collect(&mut play, &mut samples, 2, Facts, "fact");
    check(&play.talk, Stage::Fact, &samples, BAD_CODE);
    collect(&mut play, &mut samples, 3, Facts, "fact");
    check(&play.talk, Stage::Option, &samples, BAD_CODE);
    collect(&mut play, &mut samples, 1, Options, "option");
    check(&play.talk, Stage::Option, &samples, BAD_CODE);
    play.pass_due();
    vote(&mut play, &mut samples, 1, 0, First);
    let refusal = play.say(&play.code(2), "score A=4 B=5\nQuartzReason0End");
    assert_eq!(refusal.exit(), 2);
    check(&play.talk, Stage::First, &samples, refusal);
    vote(&mut play, &mut samples, 2, 1, First);
    check(&play.talk, Stage::First, &samples, refusal);
    vote(&mut play, &mut samples, 3, 2, First);
    check(&play.talk, Stage::Object, &samples, BAD_CODE);
    play.cast(2, "objection --to C\nThe slope is steep.");
    check(&play.talk, Stage::Object, &samples, BAD_CODE);
    play.pass_due();
    check(&play.talk, Stage::Answer, &samples, BAD_CODE);
    play.pass_due();
    check(&play.talk, Stage::Last, &samples, BAD_CODE);
    vote(&mut play, &mut samples, 1, 3, Last);
    check(&play.talk, Stage::Last, &samples, BAD_CODE);
    let old_revision = play.code(1);
    vote(&mut play, &mut samples, 2, 4, Last);
    check(&play.talk, Stage::Last, &samples, BAD_CODE);
    vote(&mut play, &mut samples, 3, 5, Last);
    check(&play.talk, Stage::Ruling, &samples, BAD_CODE);

    // An unused revision from the old vote must yield only the new order.
    assert_eq!(play.order(None).exit(), 0);
    let refusal = play.say(&old_revision, "score A=4 B=6 C=8\nQuartzReason3End");
    assert_eq!(
        refusal,
        Reply::Refused(Refusal::NewOrder { card: 0, newest: 1 })
    );
    vote(&mut play, &mut samples, 1, 6, NewLast);
    check(&play.talk, Stage::Restart, &samples, refusal);
    vote(&mut play, &mut samples, 2, 7, NewLast);
    vote(&mut play, &mut samples, 3, 8, NewLast);
    assert_eq!(
        play.send(Input::Rule(Rule {
            id: rid("rule"),
            track: MAIN,
            actor: Control::Terminal,
            run: 1,
            choice: OptionId::parse("A"),
            reason: "Rule for the path."
        }))
        .exit(),
        0
    );
    check(&play.talk, Stage::Ruled, &samples, BAD_CODE);
}

#[test]
fn a_ballot_stays_sealed_in_a_step_that_is_no_vote() {
    let mut play = Play::open(3, false, 27);
    let mut samples = Vec::new();
    for n in 1..=3 {
        collect(&mut play, &mut samples, n, Facts, "fact");
    }
    collect(&mut play, &mut samples, 1, Options, "option");
    play.pass_due();
    vote(&mut play, &mut samples, 1, 0, First);
    let ballot = play.talk.entry(samples[4].id).unwrap().clone();
    play.cast(2, "score A=0 B=0 C=0");
    play.cast(3, "score A=0 B=0 C=0");

    // No format of today makes this row. It guards a later one.
    let mut row = ballot.row;
    row.place = play.talk.current(MAIN).unwrap().0;
    row.used = Duration::ZERO;
    let id = EntryNo::new(u64::try_from(play.talk.entries().count()).unwrap() + 1).unwrap();
    let body = Some("QuartzEarlyValueEnd".to_owned());
    Planned {
        n: id,
        draft: Draft { row, body },
    }
    .apply(&mut play.talk)
    .unwrap();
    let early = Sample {
        batch: First,
        author: seat(1),
        id,
        marker: "QuartzEarlyValueEnd".into(),
        ballot: samples.pop().unwrap().ballot,
    };
    check(&play.talk, Stage::Object, &[early], BAD_CODE);
}

/// Each view of the talk that a viewer other than s2 can ask for.
fn views_without_the_second_seat(talk: &Talk) -> Vec<(ViewKind, String)> {
    let ids = || talk.entries().map(|row| row.n);
    let mut texts = Vec::new();
    for viewer in [
        Viewer::Seat(seat(1)),
        Viewer::Seat(seat(3)),
        Viewer::Person,
        Viewer::Lead,
    ] {
        let mut look = |kind: ViewKind, request: Request<'_>| {
            let out = render(talk, MAIN, viewer, request).unwrap();
            texts.push((kind, format!("{} {}", out.exit, out.text)));
        };
        if let Viewer::Seat(seat) = viewer {
            let card = || SeatCard {
                seat,
                key: &KEY,
                wait: false,
                elapsed: Duration::ZERO,
            };
            look(ViewKind::RelayCard, Request::RelayCard(card()));
            look(
                ViewKind::CliCard,
                Request::CliCard(CliCard {
                    seat: card(),
                    word: WORD,
                    end: "endword",
                    page: 1,
                }),
            );
        }
        look(ViewKind::Due, Request::Due(()));
        look(ViewKind::Watch, Request::Watch(Duration::ZERO));
        look(ViewKind::Result, Request::Result(()));
        look(ViewKind::ResultPerson, Request::ResultPerson(()));
        look(ViewKind::ResultDetails, Request::ResultDetails(()));
        look(ViewKind::ResultSame, same(&join(), ResultForm::Details));
        look(ViewKind::Why, Request::Why(None));
        for id in ids() {
            look(ViewKind::Why, Request::Why(Some(id)));
            look(
                ViewKind::Receipt,
                Request::Receipt(Receipt {
                    reply: Reply::Saved(id),
                    submitted_pass: true,
                    word: Some(WORD),
                }),
            );
            look(
                ViewKind::ReadEntry,
                Request::ReadEntry(ReadEntry { id, word: WORD }),
            );
        }
    }
    texts
}

#[test]
fn nobody_can_tell_a_pass_from_a_vote_before_the_release() {
    let open = || {
        let mut play = Play::open(3, false, 27);
        play.pass_due();
        play.pass_due();
        play
    };
    let (mut voted, mut passed) = (open(), open());
    voted.cast(2, "score A=8 B=3");
    passed.cast(2, "pass");
    let [voted, passed] = [voted, passed].map(|play| views_without_the_second_seat(&play.talk));
    assert_eq!(voted.len(), passed.len());
    for ((kind, voted), (_, passed)) in voted.iter().zip(&passed) {
        assert!(voted == passed, "A view shows the pass: {kind:?}");
    }
}

#[test]
fn stop_releases_vote_history_but_not_an_unfinished_collect() {
    let mut play = Play::open(3, false, 3);
    let mut samples = Vec::new();
    collect(&mut play, &mut samples, 1, Facts, "fact");
    collect(&mut play, &mut samples, 2, Facts, "fact");
    let mut stopped = Play::open(3, false, 3);
    stopped.talk = play.talk.clone();
    stop(&mut stopped);
    check(&stopped.talk, Stage::StoppedFact, &samples, BAD_CODE);
    collect(&mut play, &mut samples, 3, Facts, "fact");
    collect(&mut play, &mut samples, 1, Options, "option");
    play.pass_due();
    vote(&mut play, &mut samples, 1, 0, First);
    stop(&mut play);
    check(&play.talk, Stage::StoppedVote, &samples, BAD_CODE);
}

#[test]
fn a_closed_step_names_its_silent_seat_and_no_sealed_text() {
    let mut play = Play::open(3, false, 27);
    let mut samples = Vec::new();
    for n in 1..=3 {
        collect(&mut play, &mut samples, n, Facts, "fact");
    }
    collect(&mut play, &mut samples, 1, Options, "option");
    play.pass_due();
    vote(&mut play, &mut samples, 1, 0, First);
    vote(&mut play, &mut samples, 2, 1, First);
    check(&play.talk, Stage::First, &samples, BAD_CODE);
    play.send_at(Input::Limit(MAIN), 600);
    let due = render(&play.talk, MAIN, Viewer::Person, Request::Due(())).unwrap();
    assert!(due.text.contains("No answer in step 3 (first vote): s3."));
    check(&play.talk, Stage::Object, &samples, BAD_CODE);
}

#[test]
fn a_silent_act_shows_no_sealed_text() {
    let mut play = Play::open(3, false, 27);
    let mut samples = Vec::new();
    for n in 1..=3 {
        collect(&mut play, &mut samples, n, Facts, "fact");
    }
    collect(&mut play, &mut samples, 1, Options, "option");
    play.pass_due();
    vote(&mut play, &mut samples, 1, 0, First);
    let reply = play.send(Input::Silent(Silent {
        track: MAIN,
        seat: seat(3),
        actor: Control::Terminal,
        at: None,
    }));
    assert_eq!(reply.exit(), 0);
    check(&play.talk, Stage::First, &samples, reply);
    vote(&mut play, &mut samples, 2, 1, First);
    check(&play.talk, Stage::Object, &samples, reply);
}

/// Each text and each value that a viewer can get, in each view.
fn each_view(talk: &Talk, viewer: Viewer, refusals: &[Reply]) -> Vec<(ViewKind, String)> {
    let ids = || talk.entries().map(|row| row.n);
    let mut found = Vec::new();
    let joins = join();
    for &kind in ViewKind::ALL {
        let of = match viewer {
            Viewer::Seat(seat) => seat,
            Viewer::Person | Viewer::Lead => seat(1),
        };
        let card = || SeatCard {
            seat: of,
            key: &KEY,
            wait: false,
            elapsed: Duration::ZERO,
        };
        let cli = |page| CliCard {
            seat: card(),
            word: WORD,
            end: "endword",
            page,
        };
        let replies = || ids().map(Reply::Saved).chain(refusals.iter().copied());
        let receipt = |reply| {
            Request::Receipt(Receipt {
                reply,
                submitted_pass: false,
                word: Some(WORD),
            })
        };
        let requests: Vec<_> = match kind {
            ViewKind::CliCard => vec![Request::CliCard(cli(1))],
            ViewKind::RelayCard => vec![Request::RelayCard(card())],
            ViewKind::ReadPage => vec![Request::ReadPage(cli(1)), Request::ReadPage(cli(2))],
            ViewKind::ReadEntry => ids()
                .map(|id| Request::ReadEntry(ReadEntry { id, word: WORD }))
                .collect(),
            ViewKind::Receipt => replies().map(receipt).collect(),
            ViewKind::RelayReceipt => replies().map(Request::RelayReceipt).collect(),
            ViewKind::Due => vec![Request::Due(())],
            ViewKind::DueJson => vec![Request::DueJson(())],
            ViewKind::Watch => vec![Request::Watch(Duration::ZERO)],
            ViewKind::Result => vec![Request::Result(())],
            ViewKind::ResultPerson => vec![Request::ResultPerson(())],
            ViewKind::ResultDetails => vec![Request::ResultDetails(())],
            ViewKind::ResultJson => vec![Request::ResultJson(())],
            ViewKind::ResultSame => [ResultForm::Short, ResultForm::Details, ResultForm::Json]
                .map(|form| same(&joins, form))
                .into(),
            ViewKind::Why => std::iter::once(None)
                .chain(ids().map(Some))
                .map(Request::Why)
                .collect(),
        };
        for request in requests {
            let is_card = matches!(
                kind,
                ViewKind::CliCard | ViewKind::RelayCard | ViewKind::ReadPage
            );
            let out = match render(talk, MAIN, viewer, request) {
                Err(ViewError::Row) if is_card && !matches!(viewer, Viewer::Seat(_)) => continue,
                out => out.unwrap(),
            };
            found.push((kind, out.text));
            // The JSON has each field of the data.
            found.extend(out.data.map(|data| (kind, format!("{data:?}"))));
            found.extend(out.page.map(|page| {
                let numbers = (page.pages, page.place, page.order, page.left, page.due);
                (kind, format!("{numbers:?} {:?}", page.shown))
            }));
        }
    }
    found
}

/// No viewer finds the number of another seat, or a number that the hall made of all of them.
fn numbers_are_sealed(play: &Play, votes: &[(u16, u64)], refusals: &[Reply]) {
    let seats = (1..=6).map(|n| Viewer::Seat(seat(n)));
    for viewer in seats.chain([Viewer::Person, Viewer::Lead]) {
        for (kind, text) in each_view(&play.talk, viewer, refusals) {
            for &(n, value) in votes {
                let is_own = viewer == Viewer::Seat(seat(n));
                assert!(
                    is_own || !text.contains(&value.to_string()),
                    "s{n}: {value} in {kind:?}\n{text}"
                );
            }
            for made in ["7394", "8367", "spread", "iddle number", "EST NUMBER"] {
                assert!(!text.contains(made), "{made} in {kind:?}\n{text}");
            }
        }
    }
}

#[test]
fn no_number_leaves_the_seal_before_the_release() {
    // The points between the two middle numbers are 7394 and 8367.
    let first = [7103, 7219, 7331, 7457, 7561, 7687];
    let last = [8101, 8209, 8311, 8423, 8537, 8641];
    let format = Format::parse(include_str!("../formats/forecast.toml")).unwrap();
    let mut play = Play::open_in(format, 6, false, 27, &[]);
    let fact = play.cast(1, "fact\nOne file took a day.");
    play.pass_due();
    let mut votes = Vec::new();
    let vote = |play: &mut Play, votes: &mut Vec<_>, values: [u64; 6]| {
        for (n, value) in (1..).zip(values) {
            // A refusal comes after the votes of others.
            let wrong = [format!("number 1,450\nFrom s{n}."), "number\n5".into()];
            let refusals = wrong.map(|answer| play.say(&play.code(n), &answer));
            assert!(refusals.iter().all(|reply| reply.exit() == 2));
            numbers_are_sealed(play, votes, &refusals);
            play.show(n, vec![fact]);
            play.cast(
                n,
                &format!("number {value} --because {fact}\nI say {value}."),
            );
            votes.push((n, value));
            if play.talk.result(MAIN).is_none() {
                numbers_are_sealed(play, votes, &[]);
            }
        }
    };
    vote(&mut play, &mut votes, first);
    let of = play.talk.due(MAIN).unwrap().seats[0].get();
    play.show(of, vec![fact]);
    play.cast(of, &format!("objection --to {fact}\nIt was a small file."));
    for _ in 0..2 {
        numbers_are_sealed(&play, &votes, &[]);
        play.pass_due();
    }
    vote(&mut play, &mut votes, last);

    for viewer in [Viewer::Seat(seat(6)), Viewer::Person, Viewer::Lead] {
        let result = render(&play.talk, MAIN, viewer, Request::ResultJson(())).unwrap();
        for made in ["7394", "8367", "from 7219 to 7561", "from 8101 to 8641"] {
            assert!(result.text.contains(made), "{made}\n{}", result.text);
        }
        let Some(Data::Result(data)) = result.data else {
            panic!("No data");
        };
        let middles = [data.first, data.last].map(|tally| tally.unwrap().spread.unwrap().middle);
        assert_eq!(middles, [(7331, 7457), (8311, 8423)]);
    }
}

/// What an act of a seat hides from the others.
struct Secret {
    seat: u16,
    /// The text, and the value of a ballot.
    marks: Vec<String>,
    /// Other seats can see it now.
    is_open: bool,
    /// The number of groups, for a text of a discussion. Until the release it is open only in the
    /// group of the seat.
    groups: u16,
}

impl Secret {
    /// `viewer` is a number as in `found`.
    fn is_open_to(&self, viewer: u16, seats: u16) -> bool {
        let is_seat = (1..=seats).contains(&viewer);
        let is_member = is_seat && viewer % self.groups == self.seat % self.groups;
        viewer == self.seat || self.is_open && (self.groups == 1 || is_member)
    }
}

/// The mark stands in the text, and not only as the start of a longer number.
fn holds(text: &str, mark: &str) -> bool {
    text.match_indices(mark).any(|(at, _)| {
        let next = text[at + mark.len()..].chars().next();
        !next.is_some_and(|sign| sign.is_ascii_digit())
    })
}

/// Each mark that a viewer finds, with the viewer: a seat, 0 for a person, or the next number after
/// the seats for the lead.
fn found(play: &Play, secrets: &[Secret], refusals: &[Reply]) -> Vec<(u16, ViewKind, String)> {
    let count = play.talk.roster().unwrap().seats.len() as u16;
    let seats = (1..=count).map(|n| (n, Viewer::Seat(seat(n))));
    let mut found = Vec::new();
    for (viewer, of) in seats.chain([(0, Viewer::Person), (count + 1, Viewer::Lead)]) {
        for (kind, text) in each_view(&play.talk, of, refusals) {
            let hidden = secrets
                .iter()
                .filter(|secret| !secret.is_open_to(viewer, count));
            let marks = hidden.flat_map(|secret| &secret.marks);
            found.extend(
                marks
                    .filter(|mark| holds(&text, mark))
                    .map(|mark| (viewer, kind, mark.clone())),
            );
            assert!(
                play.talk.result(MAIN).is_some() || !text.contains("Tally {"),
                "A count in {kind:?} for {viewer}"
            );
        }
    }
    found
}

/// The number of the ballot decides each point, so no two ballots are equal.
fn point(ballot: usize, item: usize) -> u64 {
    let point = if item == 0 {
        ballot / 11
    } else {
        ballot * item + item
    };
    point as u64 % 11
}

/// One more act of a seat, with a text and a value that stand nowhere else.
fn hide(play: &mut Play, n: u16, secrets: &mut Vec<Secret>) {
    let act = secrets.len();
    let marker = format!("Quartz{act}End");
    let words = Words {
        points: &|item| point(act, item),
        number: 7_000_003 + act as u64 * 1_013,
        body: &|_, _| marker.clone(),
        all: false,
    };
    read(play, n);
    let text = answer(play, n, &words);
    let (head, _) = text.split_once('\n').unwrap();
    let (kind, value) = head.split_once(' ').unwrap_or((head, ""));
    let (place, _) = play.talk.current(MAIN).unwrap();
    let step = play.talk.format().steps()[usize::from(place.step) - 1].kind;

    // A refusal does not show the newest text or vote either.
    let newest = play.talk.entries().next_back().unwrap().n;
    let code = play.code(n);
    let wrong = ["Here it is.", "\nMore."].map(|end| {
        let line = format!("{kind} --to {newest} --because {newest}{end}");
        play.say(&code, &line)
    });
    assert!(wrong.iter().all(|reply| reply.exit() == 2));
    assert_eq!(found(play, secrets, &wrong), []);

    play.cast(n, &text);
    let mut marks = vec![marker];
    if step == StepKind::Vote {
        marks.push(value.into());
    }
    secrets.push(Secret {
        seat: n,
        marks,
        is_open: step == StepKind::Discuss,
        groups: if step == StepKind::Discuss {
            play.talk.roster().unwrap().groups
        } else {
            1
        },
    });
    // The texts of a collect step open when the step closes. A vote opens at the end.
    let is_closed = |place| play.talk.current(MAIN).unwrap().0 != place;
    if step == StepKind::Collect && is_closed(place) {
        for secret in secrets.iter_mut().filter(|secret| secret.marks.len() == 1) {
            secret.is_open = true;
        }
    }
}

/// Each format, with this many seats if it can have them.
fn open_each(seats: u16) -> impl Iterator<Item = (&'static str, Play)> {
    Format::names().map(move |name| {
        let format = Format::builtin(name).unwrap();
        let seats = seats.min(format.seat_range().1);
        // Only a debate has its items from the start.
        let options: &[&str] = if name == "debate" {
            &["North", "South"]
        } else {
            &[]
        };
        (name, Play::open_in(format, seats, false, 1, options))
    })
}

fn due(play: &Play) -> Vec<u16> {
    let due = play.talk.due(MAIN).unwrap();
    due.seats.into_iter().map(|seat| seat.get()).collect()
}

#[test]
fn each_format_keeps_each_text_and_each_vote_sealed_until_its_release() {
    for (name, play) in open_each(4) {
        play_sealed(name, play);
    }
}

/// Play a talk to its result, and look at each view after each act.
fn play_sealed(name: &str, mut play: Play) -> (Play, Vec<Secret>) {
    let seats = play.talk.roster().unwrap().seats.len() as u16;
    let counted = play.talk.format().result().counted + 1;
    let mut secrets = Vec::new();
    let mut is_ordered = false;
    for _ in 0..80 {
        let step = play.talk.current(MAIN).unwrap().0.step;
        let owing = due(&play);
        // An order comes before the last ballot. The old ballots stay sealed too.
        if !is_ordered && usize::from(step) == counted && owing.len() == 1 {
            let reply = play.order(None);
            assert_eq!(reply.exit(), 0);
            assert_eq!(found(&play, &secrets, &[reply]), [], "{name}");
            is_ordered = true;
            continue;
        }
        hide(&mut play, owing[0], &mut secrets);
        if play.talk.result(MAIN).is_some() {
            break;
        }
        assert_eq!(found(&play, &secrets, &[]), [], "{name}");
    }
    assert!(is_ordered && play.talk.result(MAIN).is_some(), "{name}");

    // After the release each viewer finds each sealed act of another seat with the same search.
    let ballots = secrets.iter().filter(|secret| !secret.is_open);
    let marks: BTreeSet<_> = ballots.clone().flat_map(|secret| &secret.marks).collect();
    assert_eq!(marks.len(), 2 * ballots.count(), "{name}");
    let why: BTreeSet<_> = found(&play, &secrets, &[])
        .into_iter()
        .filter_map(|(viewer, kind, mark)| (kind == ViewKind::Why).then_some((viewer, mark)))
        .collect();
    for (n, secret) in secrets.iter().enumerate() {
        for viewer in (0..=seats + 1).filter(|&viewer| !secret.is_open_to(viewer, seats)) {
            for mark in &secret.marks {
                let is_found = why.contains(&(viewer, mark.clone()));
                assert!(is_found, "{name}: viewer {viewer} does not find act {n}");
            }
        }
    }
    (play, secrets)
}

/// A talk with groups. A decision waits for a ruling at its end.
fn open_groups(name: &str, seats: u16, groups: u16) -> Play {
    let format = Format::builtin(name).unwrap();
    Play::open_groups(format, (seats, groups), name == "decision", 1, &[])
}

#[test]
fn a_discussion_stays_in_its_group_until_the_release() {
    for (name, seats, groups) in [
        ("decision", 6, 2),
        ("decision", 9, 3),
        ("forecast", 6, 2),
        ("cause", 6, 2),
    ] {
        let (mut play, secrets) = play_sealed(name, open_groups(name, seats, groups));
        let texts = secrets.iter().filter(|secret| secret.groups == groups);
        // Each seat objects, and each group answers. One answer of a seat can have two texts.
        assert!(texts.count() >= usize::from(seats + groups), "{name}");

        // Only a decision has a ruling, so only it can start again now. The old texts hide again.
        let again = ["last_vote", "objections"]
            .iter()
            .filter(|_| name == "decision");
        for from in again {
            let reply = play.order(Some(from));
            assert_eq!(reply.exit(), 0);
            assert_eq!(found(&play, &secrets, &[reply]), [], "{name}: {from}");
        }
    }
}

#[test]
fn why_shows_each_round_of_facts_only_after_its_own_close() {
    const OPEN: &str = "e1 question\ne1 person | Where does the path go?\n";
    const OLD: &str = "e3 fact\ne3 s1 | AmberBeacon\n";
    const CLOSED: &str = "e4 fact\ne4 s2 | StoneArch\ne5 pass\ne6 pass\ne7 pass\ne8 pass\n";
    const RESTART: &str = concat!(
        "e3 fact (does not count)\ne3 s1 | AmberBeacon\n",
        "e4 fact (does not count)\ne4 s2 | StoneArch\n",
        "e5 pass (does not count)\ne6 pass (does not count)\n",
        "e7 pass (does not count)\ne8 pass (does not count)\n",
        "e11 order\ne11 person | Check the flood map at revision 10.\n",
    );
    const NEW: &str = "e13 fact\ne13 s1 | CopperBeacon\n";
    const NEW_CLOSED: &str =
        "e14 fact\ne14 s2 | TimberArch\ne15 pass\ne16 pass\ne17 pass\ne18 pass\n";
    const NEXT: &str = "Run hall result t9m1.\n";

    let mut play = open_groups("decision", 6, 2);
    let check = |play: &Play, stage, public: &str, own: &str| {
        let saved = replay(&play.talk);
        for (state, talk) in [("live", &play.talk), ("replayed", &saved)] {
            for (name, viewer, extra) in [
                ("person", Viewer::Person, ""),
                ("lead", Viewer::Lead, ""),
                ("own seat", Viewer::Seat(seat(1)), own),
                ("other seat", Viewer::Seat(seat(3)), ""),
                ("other group", Viewer::Seat(seat(2)), ""),
            ] {
                let why = render(talk, MAIN, viewer, Request::Why(None)).unwrap();
                let expected = format!("{OPEN}{public}{extra}{NEXT}");
                let context = format!("{stage}, {state}, {name}");
                for mark in ["AmberBeacon", "CopperBeacon"] {
                    assert_eq!(
                        why.text.contains(mark),
                        expected.contains(mark),
                        "{context}, mark {mark}"
                    );
                }
                let lines = why
                    .text
                    .split_inclusive('\n')
                    .zip(expected.split_inclusive('\n'));
                for (n, (actual, expected)) in lines.enumerate() {
                    assert_eq!(actual, expected, "{context}, line {}", n + 1);
                }
                assert_eq!(why.text.len(), expected.len(), "{context}, byte count");
            }
        }
    };

    play.cast(1, "fact\nAmberBeacon");
    check(&play, "before the close", "", OLD);
    play.cast(2, "fact\nStoneArch");
    play.pass_due();
    check(&play, "after the close", &format!("{OLD}{CLOSED}"), "");

    assert!(matches!(
        play.order(Some("facts")),
        Reply::Ordered {
            restart: Some(1),
            ..
        }
    ));
    play.cast(1, "fact\nCopperBeacon");
    check(&play, "after the restart", RESTART, NEW);
    play.cast(2, "fact\nTimberArch");
    play.pass_due();
    check(
        &play,
        "after the new close",
        &format!("{RESTART}{NEW}{NEW_CLOSED}"),
        "",
    );
}

#[test]
fn a_late_text_of_a_discussion_stays_in_its_group() {
    for (seats, groups) in [(6, 2), (9, 3)] {
        let mut play = open_groups("forecast", seats, groups);
        let fact = play.cast(1, "fact\nOne file took a day.");
        play.pass_due();
        for n in due(&play) {
            play.cast(n, "number 7\nIt is a small file.");
        }
        let codes: Vec<_> = (1..=2).map(|n| (n, play.code(n))).collect();
        for (n, _) in &codes {
            play.show(*n, vec![fact]);
        }
        play.send_at(Input::Limit(MAIN), 600);
        assert_eq!(play.talk.current(MAIN).unwrap().0.step, 4);
        let mut secrets = Vec::new();
        for (n, code) in codes {
            let marker = format!("Quartz{n}End");
            let reply = play.say(&code, &format!("objection --to {fact}\n{marker}"));
            assert!(matches!(reply, Reply::Late(_)));
            secrets.push(Secret {
                seat: n,
                marks: vec![marker],
                is_open: true,
                groups,
            });
        }
        assert_eq!(found(&play, &secrets, &[]), []);
        // The own group sees the late text.
        let views = each_view(&play.talk, Viewer::Seat(seat(1 + groups)), &[]);
        let sees = |mark| {
            let mut texts = views.iter().map(|(_, text)| text);
            texts.any(|text| holds(text, mark))
        };
        assert!(sees("Quartz1End") && !sees("Quartz2End"));
        for n in due(&play) {
            play.cast(n, "number 7\nIt is a small file.");
        }
        for viewer in [Viewer::Person, Viewer::Lead, Viewer::Seat(seat(3))] {
            let why = render(&play.talk, MAIN, viewer, Request::Why(None)).unwrap();
            assert!(why.text.contains("Quartz1End") && why.text.contains("Quartz2End"));
        }
    }
}

fn late_collect_codes(play: &mut Play) -> (String, String) {
    play.cast(2, "fact\nThe map shows a gate.");
    play.cast(4, "fact\nThe river is low.");
    play.cast(1, "pass");
    let fact = play.code(1);
    play.pass_due();
    play.cast(2, "option\nGo north.");
    play.cast(4, "option\nGo south.");
    play.cast(1, "pass");
    let option = play.code(1);
    play.pass_due();
    (fact, option)
}

fn score_due(play: &mut Play) {
    for n in due(play) {
        play.cast(n, "score A=8 B=2\nNorth is level.");
    }
}

#[test]
fn late_collect_texts_after_a_discussion_stay_in_their_group() {
    let mut play = open_groups("decision", 6, 2);
    let (fact, option) = late_collect_codes(&mut play);
    score_due(&mut play);
    assert_eq!(play.talk.current(MAIN).unwrap().0.step, 4);
    play.cast(1, "objection --to A\nThe gate may be shut.");
    let mut late = Vec::new();
    for (code, kind, mark, at) in [
        (fact, "fact", "Amber crossing", 71),
        (option, "option", "Indigo detour", 83),
    ] {
        play.wall = at;
        let Reply::Late(id) = play.say(&code, &format!("{kind}\n{mark}")) else {
            panic!("Expected a late {kind}");
        };
        late.push((id, mark, at));
    }

    let check = |talk: &Talk, released| {
        for (viewer, who) in [
            (Viewer::Seat(seat(3)), "Own group"),
            (Viewer::Seat(seat(2)), "Other group"),
            (Viewer::Person, "Person"),
            (Viewer::Lead, "Lead"),
        ] {
            let visible = released || viewer == Viewer::Seat(seat(3));
            let why = render(talk, MAIN, viewer, Request::Why(None)).unwrap().text;
            for &(id, mark, at) in &late {
                assert_eq!(why.contains(mark), visible, "{who}: {mark}");
                let why_one = render(talk, MAIN, viewer, Request::Why(Some(id)))
                    .unwrap()
                    .text;
                assert_eq!(why_one.contains(mark), visible, "{who}: {mark}");
                if released {
                    assert!(why_one.contains(&format!("saved at Unix time {at}")));
                }
                let out = render(
                    talk,
                    MAIN,
                    viewer,
                    Request::ReadEntry(ReadEntry { id, word: WORD }),
                )
                .unwrap();
                let can_read = visible && matches!(viewer, Viewer::Seat(_));
                assert_eq!(out.text.contains(mark), can_read, "{who}: {mark}");
                assert_eq!(out.page.is_some(), can_read, "{who}: {mark}");
            }
            // The objection is the third hidden text for viewers outside the group.
            let count = "3 texts of the discussion are hidden until the last vote ends.";
            assert_eq!(why.contains(count), !visible, "{who}");
            assert_eq!(
                why.contains("hidden until the last vote ends"),
                !visible,
                "{who}"
            );
            for (kind, text) in each_view(talk, viewer, &[]) {
                if matches!(
                    kind,
                    ViewKind::CliCard
                        | ViewKind::RelayCard
                        | ViewKind::ReadPage
                        | ViewKind::Due
                        | ViewKind::DueJson
                        | ViewKind::Watch
                ) {
                    for &(id, mark, _) in &late {
                        assert!(!text.contains(mark), "{who} {kind:?}: {mark}");
                        assert!(!holds(&text, &id.to_string()), "{who} {kind:?}: {id}");
                    }
                }
            }
        }
    };
    check(&replay(&play.talk), false);
    for _ in 0..2 {
        if play.talk.current(MAIN).unwrap().0.step == 4 {
            play.pass_due();
        }
    }
    score_due(&mut play);
    check(&replay(&play.talk), true);
}

#[test]
fn other_late_collect_texts_keep_their_public_history() {
    for groups in [1, 2] {
        let mut play = open_groups("decision", 6, groups);
        let (fact, _) = late_collect_codes(&mut play);
        if groups == 1 {
            score_due(&mut play);
        }
        let Reply::Late(id) = play.say(&fact, "fact\nThe path crosses a bridge.") else {
            panic!("Expected a late fact");
        };
        if groups == 2 {
            score_due(&mut play);
        }
        let talk = replay(&play.talk);
        let why = render(&talk, MAIN, Viewer::Person, Request::Why(Some(id))).unwrap();
        assert!(why.text.contains("The path crosses a bridge."));
        assert!(!why.text.contains("saved at Unix time"));
    }
}

#[test]
fn a_saved_page_does_not_let_another_group_name_a_late_fact() {
    let mut play = open_groups("decision", 6, 2);
    let (fact, _) = late_collect_codes(&mut play);
    score_due(&mut play);
    let Reply::Late(id) = play.say(&fact, "fact\nA second map shows the gate.") else {
        panic!("Expected a late fact");
    };
    play.pass_due();
    assert_eq!(play.talk.current(MAIN).unwrap().0.step, 5);
    // A page saved by an older writer can have an entry that this seat can no longer read.
    play.show(2, vec![id]);
    play.show(3, vec![id]);
    play.talk = replay(&play.talk);
    let ballot = format!("score A=8 B=2 --because {id}\nThe gate is on the map.");
    assert_eq!(
        play.say(&play.code(2), &ballot),
        Reply::Refused(Refusal::Answer(Fault::Because.into()))
    );
    assert!(matches!(play.say(&play.code(3), &ballot), Reply::Saved(_)));
}

#[test]
fn collect_restarts_do_not_cross_an_unreleased_discussion() {
    let mut play = open_groups("decision", 6, 2);
    late_collect_codes(&mut play);
    score_due(&mut play);
    let mut plain = play.clone();
    assert!(matches!(
        plain.order(None),
        Reply::Ordered {
            restart: Some(3),
            ..
        }
    ));
    for (step, seconds) in [(4, 600), (5, 0)] {
        assert_eq!(play.talk.current(MAIN).unwrap().0.step, step);
        for from in ["facts", "options"] {
            let before = replay(&play.talk);
            let reply = play.send_at(
                Input::Order(GiveOrder {
                    id: rid("collect-restart"),
                    track: MAIN,
                    actor: Control::Terminal,
                    text: "Check the cost.",
                    from: Some(from),
                    retire: None,
                }),
                seconds,
            );
            assert_eq!(reply.exit(), 3, "step {step}, from {from}");
            assert!(play.talk == before, "The refused order changed the talk.");
            let request = Request::Receipt(Receipt {
                reply,
                submitted_pass: false,
                word: None,
            });
            let out = render(&play.talk, MAIN, Viewer::Person, request).unwrap();
            assert_eq!(
                out.text,
                concat!(
                    "Not saved. The groups could read each other if this step starts again.\n",
                    "Run hall order \"TEXT\" --talk t9m1, or open a new talk.\n",
                )
            );
        }
        if step == 4 {
            play.pass_due();
            play.talk = replay(&play.talk);
        }
    }
    assert!(matches!(
        play.order(Some("last_vote")),
        Reply::Ordered {
            restart: Some(5),
            ..
        }
    ));
}

#[test]
fn collect_restarts_still_work_outside_the_sealed_discussion() {
    for (groups, discuss) in [(1, true), (2, false), (2, true)] {
        let mut play = open_groups("decision", 6, groups);
        late_collect_codes(&mut play);
        if discuss {
            score_due(&mut play);
        }
        let released = groups == 2 && discuss;
        if released {
            play.pass_due();
            score_due(&mut play);
        }
        assert!(
            matches!(play.order(Some("facts")), Reply::Ordered { restart: Some(1), after_release, .. } if after_release == released)
        );
        if released {
            late_collect_codes(&mut play);
            score_due(&mut play);
            play.pass_due();
            score_due(&mut play);
            let out = render(&play.talk, MAIN, Viewer::Person, Request::Result(())).unwrap();
            assert!(
                out.text
                    .contains("The groups could read each other before this vote.")
            );
        }
    }
}

#[test]
fn a_fact_in_a_lead_order_goes_to_all_groups_at_once() {
    let mut play = open_groups("decision", 6, 2);
    late_collect_codes(&mut play);
    score_due(&mut play);
    let body = "The lead saw a bridge this morning.";
    let reply = play.send(Input::Order(GiveOrder {
        id: rid("lead-fact"),
        track: MAIN,
        actor: Control::Lead(Door::Relay),
        text: body,
        from: None,
        retire: None,
    }));
    assert_eq!(reply.exit(), 0);
    assert!(!play.talk.ballots_released(MAIN));
    for n in [1, 2] {
        let viewer = Viewer::Seat(seat(n));
        let why = render(&play.talk, MAIN, viewer, Request::Why(None)).unwrap();
        assert!(why.text.contains(body));
        let card = Request::RelayCard(SeatCard {
            seat: seat(n),
            key: &KEY,
            wait: false,
            elapsed: Duration::ZERO,
        });
        assert!(
            render(&play.talk, MAIN, viewer, card)
                .unwrap()
                .text
                .contains(body)
        );
    }
}

#[test]
fn a_hidden_text_looks_like_a_hidden_vote_and_like_no_entry() {
    let mut play = open_groups("decision", 6, 2);
    let has_line = |play: &Play, viewer, line: &str| {
        let why = render(&play.talk, MAIN, viewer, Request::Why(None)).unwrap();
        why.text.contains(line)
    };
    play.cast(1, "fact\nThe map shows a gate.");
    assert!(!has_line(&play, Viewer::Person, "hidden"));
    play.pass_due();
    play.cast(1, "option\nGo north.");
    play.cast(2, "option\nGo south.");
    play.pass_due();
    let mut vote = None;
    for n in due(&play) {
        vote = Some(play.cast(n, "score A=8 B=2\nNorth is level."));
    }
    let text = play.cast(2, "objection --to A\nThe slope is steep.");
    let pass = play.cast(4, "pass");
    let look = |viewer, request| {
        let out = render(&play.talk, MAIN, viewer, request).unwrap();
        (out.exit, out.text, out.page.is_some())
    };
    let ids = [text, pass, vote.unwrap(), EntryNo::new(999).unwrap()];
    for id in ids {
        for viewer in [Viewer::Seat(seat(1)), Viewer::Person, Viewer::Lead] {
            let why = "No entry to show.\nRun hall result t9m1.\n";
            let found = look(viewer, Request::Why(Some(id)));
            assert_eq!(found, (0, why.into(), false), "{id}");
        }
        let read = format!("No entry to show. Run hall next {WORD}.\n");
        let request = Request::ReadEntry(ReadEntry { id, word: WORD });
        let found = look(Viewer::Seat(seat(1)), request);
        assert_eq!(found, (2, read, false), "{id}");
    }

    // The history counts the texts that it hides, and no pass.
    let line = "1 text of the discussion is hidden until the last vote ends.\n";
    for (viewer, expected) in [
        (Viewer::Person, true),
        (Viewer::Lead, true),
        (Viewer::Seat(seat(1)), true),
        (Viewer::Seat(seat(6)), false),
    ] {
        assert_eq!(has_line(&play, viewer, line), expected);
    }
    play.cast(1, "objection --to A\nThe road is long.");
    let lines = "2 texts of the discussion are hidden until the last vote ends.\n";
    assert!(has_line(&play, Viewer::Person, lines));
    assert!(has_line(&play, Viewer::Seat(seat(1)), line));
    stop(&mut play);
    assert!(!has_line(&play, Viewer::Person, "hidden"));
}

/// The answer of a seat, or its answer in the other talk. There s1 votes the same. The others give other points,
/// reasons and facts, and s2 passes.
fn act(play: &mut Play, n: u16, is_other: bool) {
    let is_vote = {
        let (place, _) = play.talk.current(MAIN).unwrap();
        play.talk.format().steps()[usize::from(place.step) - 1].kind == StepKind::Vote
    };
    let differs = is_vote && is_other && n > 1;
    if differs && n == 2 {
        play.cast(n, "pass");
        return;
    }
    let ballot = usize::from(n) + if differs { 40 } else { 0 };
    let words = Words {
        points: &|item| point(ballot, item),
        number: ballot as u64,
        body: &|i, _| format!("Text {i} of {ballot}."),
        all: true,
    };
    let mut text = answer(play, n, &words);
    if differs && let Some((start, ids)) = text.clone().split_once(" --because ") {
        let (ids, reason) = ids.split_once('\n').unwrap();
        let last = ids.rsplit(',').next().unwrap();
        text = format!("{start} --because {last}\n{reason}");
    }
    play.cast(n, &text);
}

#[test]
fn no_view_of_another_viewer_changes_with_the_votes_of_a_seat() {
    // With more than 12 seats a card has only some of the facts.
    for (name, mut play) in open_each(13) {
        let mut other = play.clone();
        let mut compared = 0;
        for _ in 0..100 {
            let owing = due(&play);
            assert!(owing == due(&other), "{name}");
            let before = play.talk.current(MAIN).unwrap().0;
            read(&mut play, owing[0]);
            read(&mut other, owing[0]);
            act(&mut play, owing[0], false);
            act(&mut other, owing[0], true);
            let is_ended = play.talk.result(MAIN).is_some();
            // The views change most when a step begins and before the last ballot of a vote.
            let is_new = play.talk.current(MAIN).unwrap().0 != before;
            if !is_new && !is_ended && owing.len() != 2 {
                continue;
            }
            for viewer in [Viewer::Seat(seat(1)), Viewer::Person, Viewer::Lead] {
                let views = each_view(&play.talk, viewer, &[]);
                let others = each_view(&other.talk, viewer, &[]);
                let pairs = || views.iter().zip(&others);
                let changed = pairs().find(|(one, two)| one != two);
                if is_ended {
                    assert!(changed.is_some(), "{name}: the result hides the votes");
                } else {
                    let kind = changed.map(|((kind, _), _)| kind);
                    assert_eq!(kind, None, "{name} {before:?}");
                    assert_eq!(views.len(), others.len(), "{name}");
                }
            }
            compared += 1;
            if is_ended {
                break;
            }
        }
        assert!(
            play.talk.result(MAIN).is_some() && compared > 3,
            "{name}: {compared}"
        );
    }
}

#[test]
fn no_viewer_learns_before_the_release_that_a_vote_names_findings_as_the_same() {
    let format = Format::builtin("review").unwrap();
    let mut play = Play::open_in(format, 4, false, 1, &[]);
    for n in 1..=3 {
        play.cast(n, &format!("finding\nPage {n} has no source."));
    }
    act(&mut play, 4, false);
    let mut other = play.clone();
    let plain = "score A=9 B=4 C=9";
    let mine = play.cast(1, plain);
    assert_eq!(other.cast(1, &format!("{plain} --same A=C")), mine);
    let viewers = [
        Viewer::Seat(seat(2)),
        Viewer::Seat(seat(4)),
        Viewer::Person,
        Viewer::Lead,
    ];
    for n in [2, 3] {
        for (at, viewer) in viewers.into_iter().enumerate() {
            let views = each_view(&play.talk, viewer, &[]);
            let others = each_view(&other.talk, viewer, &[]);
            assert_eq!(views.len(), others.len());
            let changed = views.iter().zip(&others).find(|(one, two)| one != two);
            assert_eq!(changed.map(|((kind, _), _)| kind), None, "viewer {at}");
        }
        play.cast(n, plain);
        other.cast(n, plain);
    }
    // With the release, the word is there.
    for (at, viewer) in viewers.into_iter().enumerate() {
        let views = each_view(&other.talk, viewer, &[]);
        assert!(
            views.iter().any(|(_, text)| text.contains("same A=C")),
            "viewer {at}"
        );
    }
}
