#![allow(clippy::unwrap_used)]

mod support;

use std::time::Duration;

use hall_core::engine::{Control, Input, Planned, Refusal, Reply, Rule, Silent, Stop};
use hall_core::entry::{Draft, EntryNo, SeatId};
use hall_core::format::Format;
use hall_core::talk::{MAIN, Outcome, Talk};
use hall_core::text::{AnswerError, Fault, OptionId};
use hall_core::view::{
    CliCard, Data, Output, ReadEntry, Receipt, Request, SeatCard, ViewError, ViewKind, Viewer,
    render,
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
        ViewKind::Result | ViewKind::ResultJson | ViewKind::Why
    );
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
                ViewKind::ResultJson => vec![(Request::ResultJson(()), None)],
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
                        ViewKind::Result | ViewKind::ResultJson
                            if i == 1 && matches!(stage, Stage::Ruling) =>
                        {
                            Seen::Body
                        }
                        // A result shows each option.
                        ViewKind::Result | ViewKind::ResultJson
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
            ViewKind::ResultJson => vec![Request::ResultJson(())],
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
            match out.data {
                Some(Data::Result(data)) => {
                    let counts = format!("{:?} {:?} {:?}", data.first, data.last, data.ruling);
                    let texts = [data.against_text, data.ruling_reason]
                        .into_iter()
                        .flatten();
                    let lines = data.options.into_iter().map(|line| line.text);
                    let open = data.open_objection_texts.into_iter().map(|line| line.text);
                    found.extend(texts.chain(lines).chain(open).map(|text| (kind, text)));
                    found.push((kind, counts));
                }
                Some(Data::Due(data)) => {
                    found.push((kind, format!("{} {:?}", data.name, data.no_answer)));
                }
                None => (),
            }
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
