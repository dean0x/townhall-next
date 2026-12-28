#![allow(clippy::unwrap_used)]

pub mod answers;
pub mod support;

use std::time::Duration;

use answers::{Words, answer, read};
use hall_core::engine::{Control, Input, Open, Refusal, Reply, Rule, Say, Stop};
use hall_core::entry::{Door, TalkId};
use hall_core::format::Format;
use hall_core::talk::{MAIN, Outcome, Talk};
use hall_core::text::{AnswerInput, OptionId};
use hall_core::view::{
    CliCard, Data, Output, Receipt, Request, SeatCard, Viewer, render, seat_list,
};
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

    let result = render(&play.talk, MAIN, Viewer::Person, Request::ResultDetails(())).unwrap();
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
    let choice = OptionId::parse(choice).unwrap();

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
                groups: 1,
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
    let result = render(&play.talk, MAIN, Viewer::Person, Request::ResultDetails(())).unwrap();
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
    let result = render(&play.talk, MAIN, Viewer::Person, Request::ResultDetails(())).unwrap();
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

#[test]
fn a_long_list_of_seats_has_ranges_and_a_short_one_names_each_seat() {
    let names = |seats: &[u16]| seat_list(&seats.iter().map(|&n| seat(n)).collect::<Vec<_>>());
    let without = |gaps: &[u16]| {
        let seats: Vec<_> = (1..=500).filter(|n| !gaps.contains(n)).collect();
        names(&seats)
    };
    for (seats, expected) in [
        (&[][..], "none"),
        (&[7], "s7"),
        (&[1, 2], "s1, s2"),
        (&[1, 2, 3, 4, 5], "s1, s2, s3, s4, s5"),
        // A short list keeps its order.
        (&[4, 2, 3], "s4, s2, s3"),
        (&[1, 2, 3, 4, 5, 6], "s1 to s6"),
        (&[6, 2, 5, 1, 4, 3], "s1 to s6"),
        (&[1, 3, 5, 7, 9, 11], "s1, s3, s5, s7, s9, s11"),
        // Two neighbours are no range, and three are one.
        (&[1, 2, 4, 5, 6, 8], "s1, s2, s4 to s6, s8"),
        (&[1, 3, 4, 5, 7, 8], "s1, s3 to s5, s7, s8"),
        (
            &[65_530, 65_531, 65_532, 65_533, 65_534, 65_535],
            "s65530 to s65535",
        ),
    ] {
        assert_eq!(names(seats), expected);
    }
    for (gaps, expected) in [
        (&[][..], "s1 to s500"),
        (&[1], "s2 to s500"),
        (&[2], "s1, s3 to s500"),
        (&[3], "s1, s2, s4 to s500"),
        (&[481], "s1 to s480, s482 to s500"),
        (&[499], "s1 to s498, s500"),
        (&[500], "s1 to s499"),
        (
            &[100, 102, 105],
            "s1 to s99, s101, s103, s104, s106 to s500",
        ),
    ] {
        assert_eq!(without(gaps), expected);
    }
}

#[test]
fn the_view_of_due_seats_has_ranges_and_its_data_has_each_seat() {
    let mut play = Play::open(500, false, 1);
    for n in [4, 481] {
        play.cast(n, "fact\nThe map shows a gate.");
    }
    let due = |play: &Play| render(&play.talk, MAIN, Viewer::Person, Request::DueJson(())).unwrap();
    let out = due(&play);
    let names = "s1 to s3, s5 to s480, s482 to s500";
    assert!(
        out.text
            .contains(&format!("\nDue: {names}.\nHolds the step: {names}.\n"))
    );
    let Some(Data::Due(data)) = out.data else {
        panic!("No data.");
    };
    assert_eq!((data.seats.len(), data.holding.len()), (498, 498));
    play.send_at(Input::Limit(MAIN), 6 * 3600);
    let text = due(&play).text;
    assert!(
        text.contains(&format!("\nNo answer in step 1 (facts): {names}.\n")),
        "{text}"
    );
}

/// Play a talk of 4 seats to its end, and look at the cards of each step. If `has_texts` is false,
/// each seat passes in each step that gives only material, objections or answers.
fn cards_of(name: &str, options: &[&str], has_texts: bool, look: &mut dyn FnMut(&str, &Output)) {
    let format = Format::builtin(name).unwrap();
    let mut play = Play::open_in(format, 4, false, 1, options);
    let words = Words {
        points: &|i| 9 - i as u64,
        number: 40,
        body: &|part, _| format!("Text {part} of this seat."),
        all: false,
    };
    for _ in 0..10 {
        let due = play.talk.due(MAIN).unwrap();
        if due.seats.is_empty() {
            assert!(play.talk.result(MAIN).is_some());
            return;
        }
        let step = play.talk.format().steps()[usize::from(due.place.step) - 1].clone();
        for n in due.seats.iter().map(|seat| seat.get()) {
            for _ in 0..2 {
                read(&mut play, n);
            }
            for output in [relay_card(&play, n), cli_card(&play, n)] {
                look(&step.name, &output);
            }
            let is_silent = ["facts", "events", "objections", "answers"].contains(&&*step.name);
            if is_silent && !has_texts {
                play.cast(n, "pass");
            } else {
                let text = answer(&play, n, &words).replace("this seat", &format!("seat {n}"));
                play.cast(n, &text);
            }
        }
    }
    panic!("{name} has no end");
}

fn relay_card(play: &Play, n: u16) -> Output {
    let request = Request::RelayCard(answers::seat_card(n));
    render(&play.talk, MAIN, Viewer::Seat(seat(n)), request).unwrap()
}

fn cli_card(play: &Play, n: u16) -> Output {
    let request = Request::CliCard(CliCard {
        seat: answers::seat_card(n),
        word: "card-word",
        end: "endcard",
        page: 1,
    });
    render(&play.talk, MAIN, Viewer::Seat(seat(n)), request).unwrap()
}

#[test]
fn each_vote_card_asks_for_a_vote_and_names_only_material_that_it_has() {
    let two: &[&str] = &["North", "South"];
    // The name for material, and whether a vote can name it.
    for (name, options, material, can_name) in [
        ("decision", two, "facts", true),
        ("review", &[], "material", false),
        ("devil", &[], "material", false),
        ("forecast", &[], "facts", true),
        ("cause", &[], "events", true),
        ("debate", two, "claims", false),
        ("retro", &[], "events", true),
    ] {
        for has_texts in [false, true] {
            let mut votes = 0;
            cards_of(name, options, has_texts, &mut |step, card| {
                let text = &card.text;
                let at = format!("{name}, {step}, {has_texts}\n{text}");
                let ask = format!(
                    "\nYou need no {material} to vote. A pass is not a vote. Vote also if you passed before.\nTo pass"
                );
                let is_vote = step == "vote" || step.ends_with("_vote");
                assert_eq!(text.matches(&ask).count(), usize::from(is_vote), "{at}");
                let old = text.contains("\nIf you can not judge: hall say ")
                    || text.contains("\nIf you have nothing to say, write only: pass\n");
                assert_eq!(old, !is_vote, "{at}");
                let last = text.lines().last().unwrap();
                assert!(last.ends_with(" pass"), "{at}");
                let names = text.contains("--because ID") && text.contains("\nID is a");
                if is_vote {
                    votes += 1;
                    assert_eq!(names, has_texts && can_name, "{at}");
                }
                if !names && !text.contains("\nID is one ") {
                    assert!(!text.contains("--because"), "{at}");
                }
                assert!(has_texts || !text.contains("--because"), "{at}");
                // A brief asks for no material, because the form of the card does it.
                assert!(!text.contains("Name up to"), "{at}");
            });
            assert!(votes >= 4, "{name}: {votes}");
        }
    }
}

#[test]
fn a_form_with_a_place_for_a_letter_says_that_a_letter_goes_there() {
    let two: &[&str] = &["North", "South"];
    let hint = |name: &str| {
        format!("\nThe {name} after --to is one letter from your card, for example A.\n")
    };
    for (name, options, letter) in [
        ("decision", two, Some("OPTION")),
        ("cause", &[], Some("CAUSE")),
        // Each seat of a debate gets its letter. Findings and facts have numbers in the form.
        ("debate", two, None),
        ("review", &[], None),
        ("forecast", &[], None),
    ] {
        let mut hints = 0;
        cards_of(name, options, true, &mut |step, card| {
            let text = &card.text;
            let is_open = letter.is_some_and(|letter| text.contains(&format!(" --to {letter}")));
            assert_eq!(text.contains(" after --to is one letter "), is_open);
            if let Some(letter) = letter.filter(|_| is_open) {
                assert_eq!(step, "objections");
                assert!(text.contains(&hint(letter)), "{text}");
                hints += 1;
            }
        });
        assert_eq!(hints > 0, letter.is_some(), "{name}");
    }
}
