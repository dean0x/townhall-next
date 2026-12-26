#![allow(clippy::unwrap_used)]

pub mod support;

use std::time::Duration;

use hall_core::engine::{Control, Input, Open, Refusal, Reply, Rule, Say, Stop};
use hall_core::entry::{Door, TalkId};
use hall_core::talk::{MAIN, Outcome, Talk};
use hall_core::text::{AnswerInput, OptionId};
use hall_core::view::{CliCard, Output, Receipt, Request, SeatCard, Viewer, render};
use support::{KEY, Play, rid, seat};

const BALLOT: &str = "score A=8 B=3\nNorth is level.";

fn reach_first(play: &mut Play) {
    play.cast(1, "fact\nThe map shows a gate.");
    play.cast(2, "fact\nThe guide shows a bridge.");
    play.pass_due();
    play.pass_due();
    assert_eq!(play.talk.current(MAIN).unwrap().0.step, 3);
}

fn cast_ballots(play: &mut Play) {
    for n in 1..=3 {
        play.cast(n, BALLOT);
    }
}

fn card(play: &Play, wait: bool) -> Output {
    let seat = seat(1);
    let request = Request::CliCard(CliCard {
        seat: SeatCard {
            seat,
            key: &KEY,
            wait,
            elapsed: Duration::ZERO,
        },
        word: "card-word",
        end: "endcard",
        page: 1,
    });
    render(&play.talk, MAIN, Viewer::Seat(seat), request).unwrap()
}

#[test]
fn five_workers_give_fifty_seats_thirty_minutes_for_facts() {
    let small = Play::open(3, false, 1);
    assert_eq!(small.talk.current(MAIN).unwrap().1.limit.as_secs(), 900);

    let mut play = Play::open(50, false, 1);
    let (place, plan) = play.talk.current(MAIN).unwrap();
    assert_eq!(plan.limit.as_secs(), 1_800);
    play.cast(2, "fact\nThe guide shows a bridge.");
    let reply = play.send_at(
        Input::Say(Say {
            code: &play.code(1),
            answer: AnswerInput::Relay("fact\nThe map shows a gate."),
            door: Door::Relay,
        }),
        1_799,
    );
    assert!(matches!(reply, Reply::Saved(_)));
    assert!(play.talk.close_for(place).is_none());
    assert_eq!(play.talk.current(MAIN).unwrap().0, place);

    play.send_at(Input::Limit(MAIN), 1);
    assert!(play.talk.close_for(place).unwrap().timed_out);
    assert_eq!(play.talk.current(MAIN).unwrap().0.step, 2);
}

#[test]
fn the_printed_ruling_command_uses_the_run_even_after_an_order() {
    let mut play = Play::open(3, true, 1);
    assert!(matches!(
        play.order(None),
        Reply::Ordered {
            order: 1,
            restart: None,
            ..
        }
    ));
    reach_first(&mut play);
    cast_ballots(&mut play);
    play.pass_due();
    cast_ballots(&mut play);

    let result = render(&play.talk, MAIN, Viewer::Person, Request::Result(())).unwrap();
    assert_eq!(result.exit, 0);
    let line = result
        .text
        .lines()
        .find(|line| line.starts_with("Run hall rule "))
        .unwrap();
    let command = line
        .strip_prefix("Run hall rule ")
        .unwrap()
        .strip_suffix('.')
        .unwrap();
    let (target, choice) = command.split_once(' ').unwrap();
    let (talk, run) = target.rsplit_once("-o").unwrap();
    assert_eq!(&TalkId::parse(talk).unwrap(), play.talk.id());
    let [letter] = choice.as_bytes() else {
        panic!("The printed choice is not one letter");
    };
    let choice = OptionId::new(*letter).unwrap();

    let reply = play.send(Input::Rule(Rule {
        id: rid("rule"),
        track: MAIN,
        actor: Control::Terminal,
        run: run.parse().unwrap(),
        choice: Some(choice),
        reason: "Use the level path.",
    }));
    let Reply::Saved(entry) = reply else {
        panic!("The printed ruling command did not save a ruling");
    };
    let result = play.talk.result(MAIN).unwrap();
    assert_eq!(result.outcome, Some(Outcome::Ruled));
    assert_eq!(result.ruling, Some((entry, Some(choice))));
    assert_eq!(line, "Run hall rule t9m1-o0 A.");
}

#[test]
fn a_seat_with_a_saved_vote_can_stop_or_request_a_change() {
    let mut play = Play::open(3, false, 1);
    reach_first(&mut play);
    let message = "You have voted. You can stop here.";
    assert!(!card(&play, true).text.contains(message));
    play.cast(1, BALLOT);

    let waiting = card(&play, true);
    assert!(waiting.text.lines().any(|line| line == message));
    assert!(!waiting.text.contains("hall say "));
    let change = card(&play, false);
    assert!(change.text.lines().any(|line| line == message));
    assert!(change.text.contains("hall say "));
}

#[test]
fn a_seat_is_told_when_its_first_vote_does_not_count() {
    let mut play = Play::open(3, false, 1);
    reach_first(&mut play);
    cast_ballots(&mut play);
    play.pass_due();
    let message = "Your first vote does not count.";
    let before = card(&play, false);
    assert!(before.text.contains("YOUR FIRST VOTE "));
    assert!(!before.text.contains(message));

    assert!(matches!(
        play.order(None),
        Reply::Ordered {
            restart: Some(5),
            ..
        }
    ));
    let after = card(&play, false);
    assert!(after.text.lines().any(|line| line == message));
    assert!(!after.text.contains("YOUR FIRST VOTE "));
}

#[test]
fn a_saved_cli_answer_says_to_stop_or_wait_as_requested_at_open() {
    for (stay, expected) in [
        (false, "Stop here."),
        (
            true,
            "Your seat is not finished. Run this now: hall next card-word --wait",
        ),
    ] {
        let mut play = Play::open(3, false, 1);
        play.talk = Talk::new(play.talk.id().clone(), play.talk.format().clone());
        assert!(matches!(
            play.send(Input::Open(Open {
                id: rid("open"),
                question: "Where does the path go?",
                options: &["North", "South"],
                seats: 3,
                width: 5,
                ruling: false,
                stay,
                again: false,
                door: Door::Terminal,
            })),
            Reply::Saved(_)
        ));
        let reply = play.send(Input::Say(Say {
            code: &play.code(1),
            answer: AnswerInput::Cli {
                head: &["fact"],
                body: "The map shows a gate.",
            },
            door: Door::Terminal,
        }));
        assert!(matches!(reply, Reply::Saved(_)));
        let receipt = Request::Receipt(Receipt {
            reply,
            word: Some("card-word"),
            submitted_pass: false,
        });

        let out = render(&play.talk, MAIN, Viewer::Seat(seat(1)), receipt).unwrap();
        assert_eq!(out.exit, 0);
        assert_eq!(out.text.lines().last(), Some(expected));
    }
}

#[test]
fn a_refused_seat_gets_only_a_command_that_it_can_run() {
    let play = Play::open(3, false, 1);
    for refusal in [Refusal::NotDue, Refusal::Full] {
        let next = |viewer, word| {
            let receipt = Request::Receipt(Receipt {
                reply: Reply::Refused(refusal),
                word,
                submitted_pass: false,
            });
            let out = render(&play.talk, MAIN, viewer, receipt).unwrap();
            out.text.lines().last().unwrap().to_owned()
        };
        // A seat at its limit can also not run hall next.
        let last = match refusal {
            Refusal::Full => "Stop here.",
            _ => "Run hall next card-word.",
        };
        assert_eq!(next(Viewer::Seat(seat(1)), Some("card-word")), last);
        assert_eq!(next(Viewer::Lead, None), "Run hall due t9m1.");
    }
}

fn result_after(ballot: &str) -> String {
    let mut play = Play::open(3, true, 1);
    reach_first(&mut play);
    for _ in 0..2 {
        for n in 1..=3 {
            play.cast(n, ballot);
        }
        play.pass_due();
    }
    let result = render(&play.talk, MAIN, Viewer::Person, Request::Result(())).unwrap();
    assert_eq!(result.exit, 0);
    result.text
}

#[test]
fn the_printed_ruling_command_names_the_winner() {
    let text = result_after("score A=3 B=8\nSouth is dry.");
    assert!(text.ends_with("\nRun hall rule t9m1-o0 B.\n"), "{text}");
    // The best option is first, and its text is below its letter.
    let options =
        "\nOPTIONS, best first\nOPTION B\ne3 person | South\nOPTION A\ne2 person | North\n";
    assert!(text.contains(options), "{text}");
    let words = "\nA ruling is the final decision. A person, or an agent with the lead word, can choose each option, also one that is not at the top, or none.\nFor another choice, write its letter, or none, in place of B.\n";
    assert!(text.contains(words), "{text}");
    assert!(!text.contains("LETTER"));
}

#[test]
fn a_result_with_no_ballot_does_not_say_best_first() {
    let mut play = Play::open(3, false, 1);
    reach_first(&mut play);
    let stop = Input::Stop(Stop {
        id: rid("stop"),
        track: MAIN,
        actor: Control::Terminal,
        reason: None,
    });
    assert_eq!(play.send(stop).exit(), 0);
    let result = render(&play.talk, MAIN, Viewer::Person, Request::Result(())).unwrap();
    let options = "\nOPTIONS\nOPTION A\ne2 person | North\nOPTION B\ne3 person | South\n";
    assert!(result.text.contains(options), "{}", result.text);
    assert!(!result.text.contains("best first"), "{}", result.text);
}

#[test]
fn the_printed_ruling_command_names_no_option_in_a_tie() {
    let text = result_after("score A=6 B=6\nBoth are dry.");
    let end = "\nEqual at the top: A, B. Write a letter, or none, in place of LETTER.\nRun hall rule t9m1-o0 LETTER.\n";
    assert!(text.ends_with(end), "{text}");
}

#[test]
fn a_seat_of_an_ended_talk_gets_no_more_command() {
    let mut play = Play::open(3, true, 1);
    reach_first(&mut play);
    let code = play.code(1);
    assert_eq!(
        play.send(Input::Stop(Stop {
            id: rid("stop"),
            track: MAIN,
            actor: Control::Terminal,
            reason: None,
        }))
        .exit(),
        0
    );
    let end = "This talk ended: STOPPED.\nYour seat is finished. Stop here.\n";
    for wait in [false, true] {
        let text = card(&play, wait).text;
        assert!(text.ends_with(end), "{text}");
        assert!(!text.contains("hall "), "{text}");
    }
    let reply = play.say(&code, BALLOT);
    let receipt = |word| {
        let request = Request::Receipt(Receipt {
            reply,
            word,
            submitted_pass: false,
        });
        render(&play.talk, MAIN, Viewer::Seat(seat(1)), request)
            .unwrap()
            .text
    };
    assert_eq!(receipt(Some("card-word")), end);
    assert!(receipt(None).ends_with("Run hall result t9m1.\n"));
}
