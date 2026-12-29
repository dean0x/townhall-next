//! A result that a reader sees with some options as one. Each expected number is counted by hand.
#![cfg(test)]

pub mod support;

use hall_core::engine::{Control, Input, Refusal, Reply, Rule, Stop};
use hall_core::format::Format;
use hall_core::talk::{MAIN, Outcome};
use hall_core::text::{Join, OptionId};
use hall_core::view::{Data, Output, Request, ResultForm, Same, Viewer, render};
use support::{Play, replay, rid};

const FORMS: [ResultForm; 3] = [ResultForm::Short, ResultForm::Details, ResultForm::Json];
const WAYS: [&str; 5] = ["North", "South", "East", "West", "Wait"];

/// A: 30, B: 27, C: 31, D: 30 and E: 5 of 5 ballots.
const FIVE: [&str; 5] = [
    "A=9 B=2 C=4 D=8 E=1",
    "A=3 B=7 C=5 D=6 E=2",
    "A=8 B=4 C=6 D=6 E=0",
    "A=4 B=9 C=7 D=3 E=1",
    "A=6 B=5 C=9 D=7 E=1",
];

/// A: 21, B: 11 and C: 17 of 3 ballots.
const THREE: [&str; 3] = ["A=8 B=5 C=1", "A=8 B=2 C=6", "A=5 B=4 C=10"];

/// A decision before its last vote, with one option for each letter of a ballot.
fn start(ruling: bool, ballots: &[&str]) -> Play {
    start_groups(1, ruling, ballots)
}

fn start_groups(groups: u16, ruling: bool, ballots: &[&str]) -> Play {
    let options = &WAYS[..ballots[0].split(' ').count()];
    let format = Format::builtin("decision").unwrap_or_else(|err| panic!("{err}"));
    let size = (ballots.len() as u16, groups);
    let mut play = Play::open_groups(format, size, ruling, 1, options);
    play.pass_due();
    play.pass_due();
    for n in (1..).zip(ballots).map(|(n, _)| n) {
        play.cast(n, &format!("score {}\nI do not know yet.", ballots[0]));
    }
    play.pass_due();
    play
}

fn vote(play: &mut Play, ballots: &[&str]) {
    for (n, points) in (1..).zip(ballots) {
        play.cast(n, &format!("score {points}\nI walked there."));
    }
}

fn decision(ruling: bool, ballots: &[&str]) -> Play {
    let mut play = start(ruling, ballots);
    vote(&mut play, ballots);
    assert!(play.talk.result(MAIN).is_some());
    play
}

fn rule(play: &Play, choice: Option<&str>) -> Play {
    let mut play = play.clone();
    let reply = play.send(Input::Rule(Rule {
        id: rid("rule"),
        track: MAIN,
        actor: Control::Terminal,
        run: 0,
        choice: choice.and_then(OptionId::parse),
        reason: "It is near.",
    }));
    assert!(matches!(reply, Reply::Saved(_)), "{reply:?}");
    play
}

fn parse(joins: &[&str]) -> Vec<Join> {
    let parse = |text: &&str| Join::parse(text).unwrap_or_else(|| panic!("No join: {text}"));
    joins.iter().map(parse).collect()
}

fn show(play: &Play, request: Request<'_>) -> Output {
    render(&play.talk, MAIN, Viewer::Person, request).unwrap_or_else(|err| panic!("{err}"))
}

fn plain(play: &Play, form: ResultForm) -> Output {
    show(
        play,
        match form {
            ResultForm::Short => Request::Result(()),
            ResultForm::Details => Request::ResultDetails(()),
            ResultForm::Json => Request::ResultJson(()),
        },
    )
}

fn same(play: &Play, joins: &[&str], form: ResultForm) -> Output {
    let joins = &parse(joins);
    show(play, Request::ResultSame(Same { joins, form }))
}

/// The text above the saved result, and the points and the ballots apart of each line. All that the
/// saved result shows, with its command and its fields, must stay the same.
fn joined(play: &Play, joins: &[&str]) -> (String, Vec<(String, i64, usize)>) {
    let mut above = Vec::new();
    let mut lines = Vec::new();
    for form in FORMS {
        let (saved, mut view) = (plain(play, form), same(play, joins, form));
        assert_eq!((saved.exit, view.exit), (0, 0));
        let start = view.text.strip_suffix(&saved.text);
        let start = start.unwrap_or_else(|| panic!("The saved text changed.\n{}", view.text));
        above.push(start.to_owned());
        if let Some(Data::Result(data)) = &mut view.data {
            for line in data.joined.take().unwrap_or_default() {
                let letters: Vec<_> = line.options.iter().map(ToString::to_string).collect();
                lines.push((letters.concat(), line.sum, line.apart));
            }
        }
        let is_equal = format!("{:?}", saved.data) == format!("{:?}", view.data);
        assert!(is_equal, "A saved field changed: {joins:?}");
    }
    assert!(above[0] == above[1] && above[1] == above[2]);
    replay(&play.talk);
    (above.swap_remove(0), lines)
}

const FIRST: &str = "Joined for this view only. No vote changes. The saved result is below.\n";

fn lines(expected: &[(&str, i64, usize)]) -> Vec<(String, i64, usize)> {
    let owned = |&(letters, sum, apart): &(&str, i64, usize)| (letters.to_owned(), sum, apart);
    expected.iter().map(owned).collect()
}

#[test]
fn two_pairs_lead_and_the_command_still_follows_the_saved_count() {
    let play = decision(true, &FIVE);
    // A=B: 9 7 8 9 6. C=D: 8 6 6 7 9.
    let (text, data) = joined(&play, &["B=A", "C=D"]);
    let expected = "\
A=B: 7.8 together. Alone: A 6.0, B 5.4. 4 of 5 ballots give A and B numbers that differ by 3 or more. Perhaps they are not the same.
C=D: 7.2 together. Alone: C 6.2, D 6.0. 2 of 5 ballots give C and D numbers that differ by 3 or more. Perhaps they are not the same.
Count with the join: A=B 7.8, C=D 7.2, E 1.0.
At the top with the join: A=B. You can name A or B in the ruling. Then give the join as the reason. The command below uses the saved count.

";
    assert_eq!(text, format!("{FIRST}{expected}"));
    assert!(!text.contains("hall "), "{text}");
    assert_eq!(data, lines(&[("AB", 39, 4), ("CD", 36, 2), ("E", 5, 0)]));

    // The saved count has C at the top, and C has no join here.
    let (text, _) = joined(&play, &["A=B"]);
    let line = "\nCount with the join: A=B 7.8, C 6.2, D 6.0. The other one has 1.0.\n";
    assert!(text.contains(line), "{text}");
    for form in FORMS {
        let view = same(&play, &["A=B"], form);
        assert_eq!(view.text.matches("hall rule ").count(), 1);
        assert!(view.text.contains("Run hall rule t9m1-o0 C."));
        if let Some(Data::Result(data)) = view.data {
            assert_eq!(data.next, "hall rule t9m1-o0 C");
            assert_eq!(data.options[0].option.to_string(), "C");
        }
    }
}

/// Group 1: A 18, B 9, C 12. Group 2: A 9, B 15, C 12. Together: A 27, B 24, C 24 of 6 ballots.
#[test]
fn the_line_of_the_groups_keeps_the_saved_count() {
    let mut play = start_groups(2, false, &["A=0 B=0 C=0"; 6]);
    vote(
        &mut play,
        &[
            "A=6 B=3 C=4",
            "A=3 B=5 C=4",
            "A=6 B=3 C=4",
            "A=3 B=5 C=4",
            "A=6 B=3 C=4",
            "A=3 B=5 C=4",
        ],
    );
    // The best points of B and C are 4 in the first group and 5 in the second.
    let (above, found) = joined(&play, &["B=C"]);
    assert_eq!(found, lines(&[("A", 27, 0), ("BC", 27, 0)]));
    assert!(!above.contains("group"), "{above}");
    let line = " Top of each group: A, B. The groups differ.\n";
    assert!(plain(&play, ResultForm::Short).text.contains(line));
}

#[test]
fn a_join_that_does_not_lead_offers_no_letter() {
    // D=E: 8 6 6 3 7. C has 31.
    let (text, data) = joined(&decision(true, &FIVE), &["D=E"]);
    let end = "\nAt the top with the join: C. The command below uses the saved count.\n\n";
    assert!(text.ends_with(end), "{text}");
    let expected = [("C", 31, 0), ("A", 30, 0), ("DE", 30, 4), ("B", 27, 0)];
    assert_eq!(data, lines(&expected));
}

#[test]
fn a_chain_of_three_is_one_line_in_each_order() {
    let play = decision(true, &FIVE);
    // B=C=E: 4 7 6 9 9.
    let (text, data) = joined(&play, &["E=B=C"]);
    let expected = "\
B=C=E: 7.0 together. Alone: C 6.2, B 5.4, E 1.0. 5 of 5 ballots give B, C and E numbers that differ by 3 or more. Perhaps they are not the same.
Count with the join: B=C=E 7.0, A 6.0, D 6.0.
At the top with the join: B=C=E. You can name B, C or E in the ruling. Then give the join as the reason. The command below uses the saved count.

";
    assert_eq!(text, format!("{FIRST}{expected}"));
    assert_eq!(data, lines(&[("BCE", 35, 5), ("A", 30, 0), ("D", 30, 0)]));
    assert_eq!(joined(&play, &["B=C=E"]), (text, data));
}

#[test]
fn a_tie_with_the_join_changes_no_outcome() {
    // B=C: 5 6 10. A has 21 too.
    let start = "B=C: 7.0 together. Alone: C 5.7, B 3.7. 3 of 3 ballots give B and C numbers that differ by 3 or more. Perhaps they are not the same.
Count with the join: A 7.0, B=C 7.0.
Equal at the top with the join: A, B=C.";
    for (ruling, end) in [
        (false, "The outcome stays ANSWERED."),
        (
            true,
            "You can name B or C in the ruling. Then give the join as the reason. The command below uses the saved count.",
        ),
    ] {
        let (text, _) = joined(&decision(ruling, &THREE), &["B=C"]);
        assert_eq!(text, format!("{FIRST}{start} {end}\n\n"));
    }
}

#[test]
fn few_ballots_apart_have_their_own_words() {
    let votes = ["A=5 B=7 C=1", "A=6 B=6 C=4", "A=8 B=6 C=5"];
    let (text, _) = joined(&decision(false, &votes), &["A=B"]);
    let line = "\nA=B: 7.0 together. Alone: A 6.3, B 6.3. No ballot gives A and B numbers that differ by 3 or more.\n";
    assert!(text.contains(line), "{text}");
    // A difference of 2 is not enough, and 3 is.
    let (text, _) = joined(&decision(false, &votes), &["B=C"]);
    assert!(
        text.contains(" 1 of 3 ballots gives B and C numbers that "),
        "{text}"
    );
}

#[test]
fn an_old_ruling_stays_and_names_its_letter() {
    let play = decision(true, &FIVE);
    let top = "At the top with the join:";
    for (choice, joins, end) in [
        (
            Some("D"),
            "C=D",
            "C=D. The ruling stays D. You read C and D as one.",
        ),
        (Some("D"), "A=B", "A=B. The ruling stays D."),
        (None, "A=B", "A=B. The ruling stays none."),
    ] {
        let (text, _) = joined(&rule(&play, choice), &[joins]);
        assert!(text.ends_with(&format!("\n{top} {end}\n\n")), "{text}");
    }
}

/// A review of three reviewers and an author. A: 15, B: 15 and C: 9 of 3 ballots.
fn review() -> Play {
    let format = Format::builtin("review").unwrap_or_else(|err| panic!("{err}"));
    let mut play = Play::open_in(format, 4, false, 1, &[]);
    for n in 1..=3 {
        play.cast(n, &format!("finding\nPage {n} has no source."));
    }
    play.pass_due();
    vote(&mut play, &["A=9 B=1 C=3", "A=2 B=8 C=3", "A=4 B=6 C=3"]);
    assert!(play.talk.result(MAIN).is_some());
    play
}

#[test]
fn two_findings_of_one_fault_count_as_one_and_none_leads() {
    // A=B: 9 8 6.
    let (text, data) = joined(&review(), &["A=B"]);
    let expected = "\
A=B: 7.7 together. Alone: A 5.0, B 5.0. 2 of 3 ballots give A and B numbers that differ by 3 or more. Perhaps they are not the same.
Count with the join: A=B 7.7, C 3.0.

";
    assert_eq!(text, format!("{FIRST}{expected}"));
    assert_eq!(data, lines(&[("AB", 23, 2), ("C", 9, 0)]));
}

fn forecast() -> Play {
    let format = Format::builtin("forecast").unwrap_or_else(|err| panic!("{err}"));
    let mut play = Play::open_in(format, 3, false, 1, &[]);
    play.pass_due();
    for _ in 0..2 {
        for n in 1..=3 {
            play.cast(n, &format!("number {n}\nI count."));
        }
        if play.talk.result(MAIN).is_none() {
            play.pass_due();
        }
    }
    assert!(play.talk.result(MAIN).is_some());
    play
}

#[test]
fn a_join_that_can_not_be_is_refused_with_one_reason() {
    let mut stopped = decision(true, &FIVE);
    let reply = stopped.send(Input::Stop(Stop {
        id: rid("stop"),
        track: MAIN,
        actor: Control::Terminal,
        reason: None,
    }));
    assert_eq!(reply.exit(), 0);
    let mut few = start(false, &THREE);
    few.pass_due();
    let format = Format::builtin("review").unwrap_or_else(|err| panic!("{err}"));
    let mut nothing = Play::open_in(format, 3, false, 1, &[]);
    nothing.pass_due();
    let five = decision(true, &FIVE);
    let details = "Run hall result t9m1 --details to see each letter.";
    let twice =
        "stands two times. Give it one time. Three letters are one join, for example --same C=D=E.";
    let no_count = "This talk has no count, so it has nothing to join. Run hall result t9m1.";
    let mut missed = Vec::new();
    for (play, joins, refusal) in [
        (
            &five,
            &["A=F"][..],
            format!("This talk has no option F. {details}"),
        ),
        (
            &five,
            &["A=B", "C=AA"],
            format!("This talk has no option AA. {details}"),
        ),
        (
            &five,
            &["A=B", "C=B"],
            format!("The letter B {twice} {details}"),
        ),
        (&five, &["D=D"], format!("The letter D {twice} {details}")),
        (
            &review(),
            &["A=D"],
            format!("This talk has no finding D. {details}"),
        ),
        (
            &forecast(),
            &["A=B"],
            "This result is a number, so it has nothing to join. Run hall result t9m1.".into(),
        ),
        (&stopped, &["A=B"], no_count.into()),
        (&few, &["A=B"], no_count.into()),
        (&nothing, &["A=B"], no_count.into()),
    ] {
        for form in FORMS {
            let view = same(play, joins, form);
            let is_right = (view.exit, view.text.trim_end()) == (2, &refusal);
            if !is_right || view.data.is_some() {
                missed.push((view.exit, refusal.clone()));
            }
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
    for wrong in [
        "", "A", "A=", "=A", "A=b", "A=B=", "A,B", "A = B", "AAA=B", "A=1",
    ] {
        assert!(Join::parse(wrong).is_none(), "{wrong}");
    }
}

#[test]
fn before_the_release_no_join_changes_the_answer() {
    let is_sealed = |play: &Play| {
        for joins in [
            &["A=B"][..],
            &["A=C", "B=D"],
            &["A=ZZ"],
            &["A=A"],
            &["A=B", "B=C"],
        ] {
            for form in FORMS {
                let (plain, view) = (plain(play, form), same(play, joins, form));
                assert_eq!(plain.exit, 3);
                let is_equal = (plain.exit, plain.text, format!("{:?}", plain.data))
                    == (view.exit, view.text, format!("{:?}", view.data));
                assert!(is_equal, "{joins:?} changes the answer.");
            }
        }
    };
    let mut play = start(true, &FIVE);
    is_sealed(&play);
    vote(&mut play, &FIVE[..4]);
    is_sealed(&play);
    // A restart closes the seal again.
    let mut play = decision(true, &FIVE);
    assert_eq!(play.order(Some("last_vote")).exit(), 0);
    is_sealed(&play);
}

/// A review before its vote. Each of the first seats wrote one finding, in this order. The last seat
/// is the author, who answers no finding.
fn found(findings: &[&str]) -> Play {
    let format = Format::builtin("review").unwrap_or_else(|err| panic!("{err}"));
    let seats = findings.len() as u16 + 1;
    let mut play = Play::open_in(format, seats, false, 1, &[]);
    for (n, finding) in (1..).zip(findings) {
        play.cast(n, &format!("finding\n{finding}"));
    }
    play.pass_due();
    play
}

const FAULT: [&str; 4] = [
    "The guide has no install command.",
    "A reader can not install the tool.",
    "No command shows how to get the tool.",
    "The install step is missing.",
];

/// The letter of each seat of `FAULT` comes from the lot, so the ballots name all four letters.
fn reviewed() -> Play {
    let mut play = found(&FAULT);
    for (n, points) in [
        (1, "A=9 B=9 C=9 D=9 --same A=B=C=D"),
        (2, "A=8 B=9 C=8 D=8 --same A=B=C=D"),
        (3, "A=9 B=9 C=9 D=9 --same D=C=B=A"),
        (4, "A=6 B=9 C=2 D=1"),
    ] {
        play.cast(n, &format!("score {points}\nIt stops a new reader."));
    }
    assert!(play.talk.result(MAIN).is_some());
    play
}

fn text(play: &Play, request: Request<'_>) -> String {
    let out = show(play, request);
    assert_eq!(out.exit, 0);
    out.text
}

fn same_text(name: &str, shown: &str, expected: &str) {
    for (n, (shown, expected)) in shown.lines().zip(expected.lines()).enumerate() {
        assert_eq!(shown, expected, "{name}, line {}", n + 1);
    }
    assert_eq!(shown.len(), expected.len(), "{name}");
}

/// The joined findings of the data: letters, agents, votes and points.
fn items(play: &Play) -> Vec<(String, Vec<u16>, usize, i64)> {
    let out = show(play, Request::ResultJson(()));
    let Some(Data::Result(data)) = out.data else {
        panic!("No data");
    };
    data.same
        .iter()
        .map(|item| {
            let letters: Vec<_> = item.options.iter().map(ToString::to_string).collect();
            let authors = item.authors.iter().map(|seat| seat.get()).collect();
            (letters.join("="), authors, item.votes, item.sum)
        })
        .collect()
}

#[test]
fn a_fault_in_four_texts_that_three_of_four_votes_call_the_same_is_one_finding() {
    let play = reviewed();
    same_text(
        "short",
        &text(&play, Request::Result(())),
        include_str!("screens/result-review-same.txt"),
    );
    same_text(
        "person",
        &text(&play, Request::ResultPerson(())),
        include_str!("screens/person-review-same.txt"),
    );
    // Each ballot counts with its highest number: 9, 9, 9 and 9. Each agent is named one time.
    assert_eq!(items(&play), [("A=B=C=D".into(), vec![1, 2, 3, 4], 3, 36)]);
    let details = text(&play, Request::ResultDetails(()));
    let block = "\nA=B=C=D: 3 of 4 votes say that these are the same.\n\nVOTES, average points";
    assert!(details.contains(block), "{details}");
    for (letter, finding) in ["A", "B", "C", "D"].into_iter().zip(FAULT) {
        assert!(
            details.contains(&format!("\nFINDING {letter}\n")),
            "{details}"
        );
        assert!(details.contains(finding), "{details}");
    }
    let why = text(&play, Request::Why(None));
    assert_eq!(why.matches(", same A=B=C=D\n").count(), 3, "{why}");
    replay(&play.talk);
}

#[test]
fn two_joined_findings_and_one_more_stand_best_first() {
    let mut play = found(&["One.", "Two.", "Three.", "Four.", "Five."]);
    for n in 1..=3 {
        play.cast(n, "score A=2 B=6 C=4 D=5 E=7 --same C=A,B=D");
    }
    play.cast(4, "score A=2 B=6 C=4 D=5 E=7 --same A=C");
    play.cast(5, "score A=2 B=6 C=4 D=5 E=7");
    // A=C counts 4 of 5 ballots, B=D 3 of 5. Points: E 35, B=D 30, A=C 20.
    let got: Vec<_> = items(&play)
        .into_iter()
        .map(|(letters, _, votes, sum)| (letters, votes, sum))
        .collect();
    assert_eq!(got, [("B=D".into(), 3, 30), ("A=C".into(), 4, 20)]);
    let short = text(&play, Request::Result(()));
    let count = "3 findings, from 5 texts. The heaviest: E 7.0, B=D 6.0, A=C 4.0.\n";
    assert!(short.contains(count), "{short}");
    let said = "\nMore than half of the votes say that joined texts are the same.\n";
    assert_eq!(short.matches(said).count(), 1, "{short}");
}

#[test]
fn only_the_votes_that_count_join_two_findings() {
    const JOIN: &str = "score A=5 B=5 --same A=B";
    const APART: &str = "score A=5 B=5";
    // One ballot alone joins nothing, two of two join.
    let mut play = found(&["One.", "Two."]);
    play.cast(1, JOIN);
    let mut late = play.clone();
    play.cast(2, JOIN);
    assert_eq!(items(&play).len(), 1);

    // A vote that a later vote replaced does not count.
    for (first, then, joins) in [(APART, JOIN, 1), (JOIN, APART, 0)] {
        let mut play = found(&["One.", "Two.", "Three."]);
        let apart = "score A=5 B=5 C=1";
        let join = "score A=5 B=5 C=1 --same A=B";
        let full = |vote| if vote == JOIN { join } else { apart };
        play.cast(1, full(first));
        play.cast(1, full(then));
        play.cast(2, join);
        play.cast(3, apart);
        assert_eq!(items(&play).len(), joins, "{first} and then {then}");
    }

    // A vote that came after the close does not count.
    late.cast(2, APART);
    assert!(items(&late).is_empty());
    let mut limit = found(&["One.", "Two.", "Three."]);
    limit.cast(1, "score A=5 B=5 C=1 --same A=B");
    limit.cast(2, "score A=5 B=5 C=1");
    let code = limit.code(3);
    limit.send_at(Input::Limit(MAIN), 4 * 60 * 60);
    let reply = limit.say(&code, "score A=5 B=5 C=1 --same A=B");
    assert_eq!(reply, Reply::Refused(Refusal::Ended(Outcome::Answered)));
    assert!(items(&limit).is_empty());

    // Nor does a vote of before an order that starts the vote again.
    let mut again = found(&["One.", "Two.", "Three."]);
    again.cast(1, "score A=5 B=5 C=1 --same A=B");
    again.cast(2, "score A=5 B=5 C=1 --same A=B");
    assert_eq!(again.order(Some("vote")).exit(), 0);
    for n in 1..=3 {
        again.cast(n, "score A=5 B=5 C=1");
    }
    assert!(items(&again).is_empty());
}

#[test]
fn a_vote_with_too_few_ballots_joins_nothing() {
    // Three of five reviewers must vote. The two that do name the same findings.
    let mut play = found(&["One.", "Two.", "Three.", "Four.", "Five."]);
    for n in 1..=2 {
        play.cast(n, "score A=5 B=5 C=1 D=1 E=1 --same A=B");
    }
    play.send_at(Input::Limit(MAIN), 4 * 60 * 60);
    let outcome = play.talk.result(MAIN).and_then(|result| result.outcome);
    assert_eq!(outcome, Some(Outcome::TooFew));
    assert!(items(&play).is_empty());
}

#[test]
fn a_reader_counts_above_the_findings_that_the_voters_joined() {
    let play = reviewed();
    let (above, lines_of_reader) = joined(&play, &["A=C"]);
    assert!(above.contains("Count with the join: "), "{above}");
    assert_eq!(lines_of_reader.len(), 3);
    assert_eq!(items(&play).len(), 1);
}
