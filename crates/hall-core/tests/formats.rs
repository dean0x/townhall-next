//! Five plays for each format. Each expected end is counted by hand from the file of the format.
#![cfg(test)]

pub mod answers;
pub mod support;

use answers::{Words, answer, long_text, read};
use hall_core::count::Tally;
use hall_core::engine::{Control, Input, Reply, Silent};
use hall_core::format::Format;
use hall_core::talk::MAIN;
use hall_core::view::{Request, Viewer, render};
use support::{Play, replay, seat};

/// The step and the round of an order, the step that starts again, and the votes that are lost.
type Lost = ((u16, u16), Option<u16>, usize);

/// An end has the outcome and the last step, the first vote, the last vote, and the number of texts
/// with no answer. A vote has the ballots, then the points of each item and the top. In a forecast
/// it has the lowest number, the half around the two middle numbers, and the highest number.
struct Case {
    name: &'static str,
    /// The least number of seats, and the answers with which each step can go on.
    least: (u16, &'static [&'static str], &'static [usize]),
    least_end: &'static str,
    /// The largest number of seats.
    most: (u16, &'static [&'static str]),
    most_end: &'static str,
    /// Each seat with an even number is silent.
    half: (u16, &'static [&'static str]),
    half_end: &'static str,
    /// The play has 4 seats, and s3 passes in each vote.
    order_options: &'static [&'static str],
    orders: &'static [Lost],
    order_end: &'static str,
}

const CASES: [Case; 7] = [
    Case {
        name: "decision",
        least: (3, &[], &[2, 2, 2, 0, 2]),
        least_end: "TIED 5 | 2: 0x2 top AB | 2: 0x2 top AB | open 0",
        most: (500, &[]),
        most_end: "TIED 5 | 500: 5000x12 top ABCDEFGHIJKL | 500: 5000x12 top ABCDEFGHIJKL | open 0",
        half: (6, &[]),
        half_end: "ANSWERED 5 | 3: 3 6 9 top C | 3: 27 21 15 top A | open 0",
        order_options: &[],
        orders: &[
            ((1, 1), None, 0),
            ((2, 1), None, 0),
            ((3, 1), Some(3), 1),
            ((4, 1), Some(3), 3),
            ((4, 2), Some(3), 3),
            ((5, 1), Some(5), 1),
        ],
        order_end: "ANSWERED 5 | 3: 3 6 9 12 top D | 3: 27 21 15 9 top A | open 0",
    },
    Case {
        name: "review",
        least: (3, &[], &[2, 0, 1]),
        // Nobody answers the two findings.
        least_end: "ANSWERED 3 | none | 1: 0x2 | open 2",
        most: (14, &[]),
        most_end: "ANSWERED 3 | none | 13: 130x39 | open 0",
        half: (7, &[]),
        half_end: "ANSWERED 3 | none | 3: 27 21 15 | open 0",
        order_options: &[],
        orders: &[((1, 1), None, 0), ((2, 1), None, 0), ((3, 1), Some(3), 1)],
        order_end: "ANSWERED 3 | none | 2: 18 14 10 | open 0",
    },
    Case {
        name: "devil",
        least: (3, &[], &[2, 0, 1]),
        least_end: "ANSWERED 3 | none | 1: 0x2 | open 2",
        most: (14, &[]),
        most_end: "ANSWERED 3 | none | 13: 130x39 | open 0",
        half: (7, &[]),
        half_end: "ANSWERED 3 | none | 3: 27 21 15 | open 0",
        order_options: &[],
        orders: &[((1, 1), None, 0), ((2, 1), None, 0), ((3, 1), Some(3), 1)],
        order_end: "ANSWERED 3 | none | 2: 18 14 10 | open 0",
    },
    Case {
        name: "forecast",
        least: (3, &[], &[2, 2, 0, 2]),
        least_end: "ANSWERED 4 | 2: 0 (0 [0 0] 0) 0 | 2: 0 (0 [0 0] 0) 0 | open 0",
        most: (500, &[]),
        // The numbers of the first vote are 1 to 500, the last ones are the largest number.
        most_end: "ANSWERED 4 | 500: 1 (126 [250 251] 375) 500 | 500: 1000000000000 (1000000000000 [1000000000000 1000000000000] 1000000000000) 1000000000000 | open 0",
        half: (6, &[]),
        half_end: "ANSWERED 4 | 3: 10 (10 [30 30] 50) 50 | 3: 50 (50 [70 70] 90) 90 | open 0",
        order_options: &[],
        orders: &[
            ((1, 1), None, 0),
            ((2, 1), Some(2), 1),
            ((3, 1), Some(2), 3),
            ((3, 2), Some(2), 3),
            ((4, 1), Some(4), 1),
        ],
        order_end: "ANSWERED 4 | 3: 10 (10 [20 20] 40) 40 | 3: 60 (60 [80 80] 90) 90 | open 0",
    },
    Case {
        name: "cause",
        least: (3, &[], &[2, 1, 2, 0, 2]),
        // One cause is alone at the top, also with no point.
        least_end: "ANSWERED 5 | 2: 0 top A | 2: 0 top A | open 0",
        most: (50, &[]),
        most_end: "TIED 5 | 50: 500x12 top ABCDEFGHIJKL | 50: 500x12 top ABCDEFGHIJKL | open 0",
        half: (6, &[]),
        half_end: "ANSWERED 5 | 3: 3 6 9 top C | 3: 27 21 15 top A | open 0",
        order_options: &[],
        orders: &[
            ((1, 1), None, 0),
            ((2, 1), None, 0),
            ((3, 1), Some(3), 1),
            ((4, 1), Some(3), 3),
            ((4, 2), Some(3), 3),
            ((5, 1), Some(5), 1),
        ],
        order_end: "ANSWERED 5 | 3: 3 6 9 12 top D | 3: 27 21 15 9 top A | open 0",
    },
    Case {
        name: "debate",
        least: (4, &["North", "South"], &[2, 2, 0, 2]),
        least_end: "TIED 4 | 2: 0x2 top AB | 2: 0x2 top AB | open 0",
        most: (12, &["North", "South", "East", "West", "Hill", "Lake"]),
        most_end: "TIED 4 | 12: 120x6 top ABCDEF | 12: 120x6 top ABCDEF | open 0",
        half: (6, &["North", "South", "East"]),
        half_end: "ANSWERED 4 | 3: 3 6 9 top C | 3: 27 21 15 top A | open 0",
        order_options: &["North", "South"],
        orders: &[
            ((1, 1), Some(1), 1),
            ((2, 1), Some(1), 3),
            ((3, 1), Some(1), 3),
            ((3, 2), Some(1), 3),
            ((4, 1), Some(4), 1),
        ],
        order_end: "ANSWERED 4 | 3: 3 6 top B | 3: 27 21 top A | open 0",
    },
    Case {
        name: "retro",
        least: (3, &[], &[2, 2, 2]),
        least_end: "ANSWERED 3 | none | 2: 0x2 | open 0",
        most: (20, &[]),
        most_end: "ANSWERED 3 | none | 20: 200x40 | open 0",
        half: (6, &[]),
        half_end: "ANSWERED 3 | none | 3: 27 21 15 | open 0",
        order_options: &[],
        orders: &[((1, 1), None, 0), ((2, 1), None, 0), ((3, 1), Some(3), 1)],
        order_end: "ANSWERED 3 | none | 3: 27 21 15 9 | open 0",
    },
];

fn open(case: &Case, (seats, options): (u16, &[&str])) -> Play {
    let format = Format::builtin(case.name).unwrap();
    Play::open_in(format, seats, false, 1, options)
}

fn at(play: &Play) -> (u16, u16) {
    let (place, _) = play.talk.current(MAIN).unwrap();
    (place.step, place.lap)
}

/// The seats that owe an answer, the smallest number first.
fn due(play: &Play) -> Vec<u16> {
    let due = play.talk.due(MAIN).unwrap();
    let mut seats: Vec<_> = due.seats.into_iter().map(|seat| seat.get()).collect();
    seats.sort_unstable();
    seats
}

fn is_ended(play: &Play) -> bool {
    play.talk.result(MAIN).is_some()
}

/// The present step is the vote that the result does not count.
fn is_first_vote(play: &Play) -> bool {
    let first = play.talk.format().result().first;
    first.is_some_and(|step| step + 1 == usize::from(at(play).0))
}

fn is_vote(play: &Play) -> bool {
    let counted = play.talk.format().result().counted;
    is_first_vote(play) || counted + 1 == usize::from(at(play).0)
}

/// The points go up with the letters in the first vote, and down in the last one.
fn say(play: &mut Play, n: u16) {
    let (points, number): (&dyn Fn(usize) -> u64, _) = if is_first_vote(play) {
        (&|item| item as u64 + 1, u64::from(n) * 10)
    } else {
        (&|item| 9 - 2 * item as u64, 100 - u64::from(n) * 10)
    };
    let words = Words {
        points,
        number,
        body: &|i, _| format!("Text {i} of seat {n}."),
        all: false,
    };
    read(play, n);
    let text = answer(play, n, &words);
    play.cast(n, &text);
}

fn silent(play: &mut Play, n: u16) {
    let reply = play.send(Input::Silent(Silent {
        track: MAIN,
        seat: seat(n),
        actor: Control::Terminal,
        at: None,
    }));
    assert!(matches!(reply, Reply::Saved(_)), "s{n}: {reply:?}");
}

/// The time of the step ends, if it is still open.
fn lapse(play: &mut Play, place: (u16, u16)) {
    if !is_ended(play) && at(play) == place {
        let limit = play.talk.current(MAIN).unwrap().1.limit;
        play.send_at(Input::Limit(MAIN), limit.as_secs());
    }
}

fn vote(tally: Option<&Tally>) -> String {
    let Some(tally) = tally else {
        return "none".into();
    };
    let mut text = format!("{}:", tally.counted.len());
    if let Some(spread) = tally.spread {
        let ((from, to), (low, high)) = (spread.half, spread.middle);
        text += &format!(
            " {} ({from} [{low} {high}] {to}) {}",
            spread.lowest, spread.highest
        );
    }
    for equal in tally.points.chunk_by(|a, b| a.sum == b.sum) {
        text += &format!(" {}", equal[0].sum);
        if equal.len() > 1 {
            text += &format!("x{}", equal.len());
        }
    }
    if !tally.top.is_empty() {
        text += " top ";
        text.extend(tally.top.iter().map(ToString::to_string));
    }
    text
}

/// The end of a talk. The replay is equal, and each person can read the result.
fn end(play: &Play) -> String {
    replay(&play.talk);
    let result = play.talk.result(MAIN).unwrap();
    let outcome = result.outcome.unwrap().name();
    for request in [
        Request::Result(()),
        Request::ResultDetails(()),
        Request::Why(None),
    ] {
        let output = render(&play.talk, MAIN, Viewer::Person, request).unwrap();
        assert_eq!(output.exit, 0);
    }
    let short = render(&play.talk, MAIN, Viewer::Person, Request::Result(())).unwrap();
    // At most eight lines and one command, also with the longest texts and the longest lists.
    assert!(short.text.lines().count() <= 9, "{}", short.text);
    for line in short.text.lines() {
        let text = line.split_once(" | ").map_or("", |(_, text)| text);
        assert!(text.chars().count() <= 106, "{line}");
        assert!(line.chars().count() <= 220, "{line}");
    }
    format!(
        "{outcome} {} | {} | {} | open {}",
        at(play).0,
        vote(result.first.as_ref()),
        vote(result.last.as_ref()),
        result.open_objections.len()
    )
}

#[test]
fn a_talk_with_only_silent_seats_ends_in_its_first_step() {
    for case in &CASES {
        let (seats, options, _) = case.least;
        for size in [(seats, options), case.most] {
            let mut play = open(case, size);
            for n in due(&play) {
                assert!(!is_ended(&play), "{} {n}", case.name);
                silent(&mut play, n);
            }
            let mut late = open(case, size);
            lapse(&mut late, (1, 1));
            for play in [play, late] {
                let end = end(&play);
                // A debate begins with a vote, and it has no ballot.
                assert!(end.starts_with("TOO_FEW 1 | "), "{}: {end}", case.name);
            }
        }
    }
}

/// In each step only this many seats answer. Each vote gives no point.
fn short_play(case: &Case, answers: &[usize]) -> Play {
    let (seats, options, _) = case.least;
    let mut play = open(case, (seats, options));
    for (step, &count) in (1..).zip(answers) {
        if is_ended(&play) {
            break;
        }
        assert_eq!(at(&play), (step, 1), "{}", case.name);
        // A seat that was silent before does not hold the step, so it answers before the step closes.
        let holding = play.talk.due(MAIN).unwrap().holding;
        let mut seats = due(&play);
        seats.sort_by_key(|&n| holding.contains(&seat(n)));
        for n in seats.into_iter().take(count) {
            read(&mut play, n);
            let words = Words {
                points: &|_| 0,
                number: 0,
                body: &|_, _| n.to_string(),
                all: false,
            };
            let text = answer(&play, n, &words);
            play.cast(n, &text);
        }
        lapse(&mut play, (step, 1));
    }
    play
}

#[test]
fn each_step_goes_on_with_its_least_answers_and_not_with_one_less() {
    for case in &CASES {
        let (_, _, answers) = case.least;
        assert_eq!(
            end(&short_play(case, answers)),
            case.least_end,
            "{}",
            case.name
        );
        for step in 0..answers.len() {
            if answers[step] > 0 {
                let mut fewer = answers.to_vec();
                fewer[step] -= 1;
                let end = end(&short_play(case, &fewer));
                let start = format!("TOO_FEW {} | ", step + 1);
                assert!(end.starts_with(&start), "{}: {end}", case.name);
            }
        }
    }
}

#[test]
fn a_talk_with_all_seats_and_the_longest_answers_ends() {
    for case in &CASES {
        let mut play = open(case, case.most);
        for _ in 0..8 {
            for n in due(&play) {
                read(&mut play, n);
                let words = Words {
                    points: &|_| 10,
                    number: if is_first_vote(&play) {
                        u64::from(n)
                    } else {
                        1_000_000_000_000
                    },
                    body: &|i, chars| long_text(&format!("{n}.{i}"), chars),
                    all: true,
                };
                let text = answer(&play, n, &words);
                play.cast(n, &text);
            }
            if is_ended(&play) {
                break;
            }
        }
        assert_eq!(end(&play), case.most_end, "{}", case.name);
    }
}

#[test]
fn a_talk_with_half_of_its_seats_silent_ends_with_an_answer() {
    for case in &CASES {
        let mut play = open(case, case.half);
        for _ in 0..8 {
            let (speakers, others): (Vec<_>, Vec<_>) = due(&play).iter().partition(|&n| n % 2 == 1);
            for n in others {
                silent(&mut play, n);
            }
            for n in speakers {
                say(&mut play, n);
            }
            if is_ended(&play) {
                break;
            }
        }
        assert_eq!(end(&play), case.half_end, "{}", case.name);
    }
}

/// All seats answer, and s3 passes in each vote.
fn finish_step(play: &mut Play) {
    for n in due(play) {
        if n == 3 && is_vote(play) {
            play.cast(n, "pass");
        } else {
            say(play, n);
        }
    }
}

fn finish(play: &mut Play) {
    for _ in 0..12 {
        if is_ended(play) {
            return;
        }
        finish_step(play);
    }
    panic!("The talk does not end.");
}

fn order(play: &mut Play, from: Option<&str>) -> (Option<u16>, usize) {
    let Reply::Ordered {
        restart, voided, ..
    } = play.order(from)
    else {
        panic!("The order is not saved.");
    };
    (restart, voided)
}

#[test]
fn an_order_in_each_step_names_the_lost_votes_and_the_talk_ends_as_before() {
    for case in &CASES {
        let mut play = open(case, (4, case.order_options));
        for &(place, restart, lost) in case.orders {
            assert_eq!(at(&play), place, "{}", case.name);
            let mut ordered = play.clone();
            let owing = due(&ordered);
            if owing.len() > 1 {
                say(&mut ordered, owing[0]);
            }
            let mut from_first = ordered.clone();
            assert_eq!(
                order(&mut ordered, None),
                (restart, lost),
                "{} {place:?}",
                case.name
            );
            assert_eq!(at(&ordered), restart.map_or(place, |step| (step, 1)));
            finish(&mut ordered);
            assert_eq!(end(&ordered), case.order_end, "{} {place:?}", case.name);

            // From the first vote on, the ballots of both votes are lost.
            let format = play.talk.format();
            if let Some(first) = format.result().first
                && place.0 == format.steps().len() as u16
            {
                let name = format.steps()[first].name.clone();
                let expected = (Some(first as u16 + 1), 3 + lost);
                assert_eq!(
                    order(&mut from_first, Some(&name)),
                    expected,
                    "{}",
                    case.name
                );
                finish(&mut from_first);
                assert_eq!(end(&from_first), case.order_end, "{}", case.name);
            }
            finish_step(&mut play);
        }
        assert_eq!(end(&play), case.order_end, "{}", case.name);
    }
}
