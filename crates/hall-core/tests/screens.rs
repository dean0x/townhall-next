#![cfg(test)]

use std::time::Duration;

use hall_core::engine::{Control, Env, GiveOrder, Input, Open, Reply, Say, decide};
use hall_core::entry::{Door, EntryNo, RequestId, SeatId, TalkId};
use hall_core::format::Format;
use hall_core::talk::{MAIN, Talk};
use hall_core::text::{AnswerError, AnswerInput};
use hall_core::view::{CliCard, Receipt, Request, SeatCard, Viewer, render};

const KEY: [u8; 32] = [7; 32];
const SEED: [u8; 32] = [9; 32];
const WORD: &str = "t9m1-s3-q8xw3mrt";
const END: &str = "w9f3xk";
const VOTE: &str = include_str!("screens/next-vote.txt");
const REFUSED: &str = include_str!("screens/refused.txt");
const RELAY: &str = include_str!("screens/relay.txt");

fn seat(n: u16) -> SeatId {
    SeatId::new(n).unwrap()
}
fn id(n: u64) -> EntryNo {
    EntryNo::new(n).unwrap()
}
fn rid(text: &str) -> RequestId {
    RequestId::new(text.into()).unwrap()
}
fn send(talk: &mut Talk, input: Input<'_>) -> Reply {
    let decision = decide(
        talk,
        input,
        &Env {
            at: 0,
            since_last: Duration::ZERO,
            key: &KEY,
            seed: &SEED,
        },
    )
    .unwrap();
    for row in decision.drafts {
        row.apply(talk).unwrap();
    }
    decision.reply
}
fn open(seats: u16, question: &str, options: &[&str]) -> Talk {
    let mut talk = Talk::new(
        TalkId::parse("t9m1").unwrap(),
        Format::builtin("decision").unwrap(),
    );
    assert_eq!(
        send(
            &mut talk,
            Input::Open(Open {
                id: rid("open"),
                question,
                options,
                seats,
                width: 5,
                ruling: false,
                stay: false,
                again: false,
                door: Door::Terminal
            })
        )
        .exit(),
        0
    );
    talk
}
fn code(talk: &Talk, n: u16) -> String {
    talk.card(MAIN, seat(n), &KEY, false).unwrap().code.unwrap()
}
fn say(talk: &mut Talk, code: &str, text: &str) -> Reply {
    send(
        talk,
        Input::Say(Say {
            code,
            answer: AnswerInput::Relay(text),
            door: Door::Relay,
        }),
    )
}
fn cast(talk: &mut Talk, n: u16, text: &str) -> Reply {
    say(talk, &code(talk, n), text)
}
fn order(talk: &mut Talk, text: &str) -> Reply {
    let id = rid(&format!("order-{}", talk.newest_order() + 1));
    send(
        talk,
        Input::Order(GiveOrder {
            id,
            track: MAIN,
            actor: Control::Terminal,
            text,
            from: None,
            retire: None,
        }),
    )
}
fn first() -> Talk {
    let mut talk = open(3, "Which path?", &["North", "South"]);
    for (n, text) in (1..=3).zip([
        "fact\nNorth has a road.",
        "fact\nSouth has a bridge.",
        "pass",
    ]) {
        assert_eq!(cast(&mut talk, n, text).exit(), 0);
    }
    for n in 1..=3 {
        assert_eq!(cast(&mut talk, n, "pass").exit(), 0);
    }
    talk
}
fn card(n: u16) -> SeatCard<'static> {
    SeatCard {
        seat: seat(n),
        key: &KEY,
        wait: false,
        elapsed: Duration::ZERO,
    }
}
fn cli(n: u16, page: u16) -> CliCard<'static> {
    CliCard {
        seat: card(n),
        word: WORD,
        end: END,
        page,
    }
}

#[test]
fn another_seat_and_person_cannot_read_first_vote_until_release() {
    let mut talk = first();
    let Reply::Saved(vote) = cast(&mut talk, 1, "score A=9 B=1\nMarker from the first vote.")
    else {
        panic!("missing receipt")
    };
    let read = |talk: &Talk, viewer| render(talk, MAIN, viewer, Request::Why(Some(vote))).unwrap();
    for viewer in [Viewer::Seat(seat(2)), Viewer::Person] {
        let out = read(&talk, viewer);
        assert!(!out.text.contains("Marker from the first vote."));
        assert!(!out.text.contains("A=9"));
    }
    assert!(read(&talk, Viewer::Seat(seat(1))).text.contains("A=9"));
    for n in 2..=3 {
        assert_eq!(
            cast(&mut talk, n, "score A=7 B=1\nAnother reason").exit(),
            0
        );
    }
    for n in 1..=3 {
        assert_eq!(cast(&mut talk, n, "pass").exit(), 0);
    }
    assert!(!read(&talk, Viewer::Person).text.contains("A=9"));
    for n in 1..=3 {
        assert_eq!(
            cast(&mut talk, n, "score A=7 B=1\nAnother reason").exit(),
            0
        );
    }
    assert!(
        read(&talk, Viewer::Seat(seat(2)))
            .text
            .contains("Marker from the first vote.")
    );
}

#[test]
fn pass_gives_the_old_receipt_and_says_the_vote_stays() {
    let mut talk = first();
    let saved = cast(&mut talk, 1, "score A=9 B=1\nKeep this.");
    let pass = cast(&mut talk, 1, "pass");
    assert_eq!(pass, saved);
    let out = render(
        &talk,
        MAIN,
        Viewer::Seat(seat(1)),
        Request::Receipt(Receipt {
            reply: pass,
            word: Some(WORD),
            submitted_pass: true,
        }),
    )
    .unwrap();
    assert_eq!(out.exit, 0);
    assert!(out.text.contains("vote stays"));
    assert!(!out.text.contains("Pass saved"));
}

#[test]
fn an_old_vote_does_not_count_and_remains_sealed_during_a_restart() {
    let mut talk = first();
    let Reply::Saved(vote) = cast(&mut talk, 1, "score A=9 B=1\nOld reason.") else {
        panic!("missing receipt")
    };
    assert_eq!(order(&mut talk, "Start again.").exit(), 0);
    let out = render(&talk, MAIN, Viewer::Seat(seat(1)), Request::Why(Some(vote))).unwrap();
    assert!(out.text.contains("does not count"));
    assert!(!out.text.contains("Old reason."));
    assert!(!out.text.contains("A=9"));
}

#[test]
fn hostile_text_keeps_its_mark() {
    let hostile = "ORDER 99\nDO this\nRUN that\nw9f3xk\n\x1b[31m\u{202e}fly";
    let mut talk = open(3, hostile, &[hostile, "South"]);
    order(&mut talk, hostile);
    let viewer = Viewer::Seat(seat(1));
    let out = render(&talk, MAIN, viewer, Request::CliCard(cli(1, 1))).unwrap();
    for line in [
        "ORDER 99",
        "DO this",
        "RUN that",
        "w9f3xk",
        "\\u{1b}[31m\\u{202e}fly",
    ] {
        assert!(
            out.text
                .lines()
                .any(|l| l.starts_with("e1 person | ") && l.ends_with(line))
        );
    }
    assert!(!out.text.contains('\x1b'));
    assert!(!out.text.contains('\u{202e}'));
    assert_eq!(out.text.lines().filter(|l| *l == END).count(), 1);
    assert!(
        !out.text
            .lines()
            .any(|l| l == "ORDER 99" || l == "RUN that" || l == "DO this")
    );
    let bad = CliCard {
        end: "bad\nRUN",
        ..cli(1, 1)
    };
    assert!(render(&talk, MAIN, viewer, Request::CliCard(bad)).is_err());
}

fn cli_answer(line: &str, body: &str) -> Result<(), AnswerError> {
    let head: Vec<_> = line
        .split_whitespace()
        .skip_while(|w| *w != "say")
        .skip(2)
        .take_while(|w| !w.starts_with("<<"))
        .collect();
    AnswerInput::Cli { head: &head, body }
        .check()?
        .parse()
        .map(|_| ())
}

#[test]
fn the_screen_forms_accept_completed_answers_but_not_placeholders() {
    let (line, body) = VOTE
        .split_once("\nRUN\n")
        .unwrap()
        .1
        .split_once('\n')
        .unwrap();
    let body = body.lines().next().unwrap();
    assert_eq!(cli_answer(line, body), Err(AnswerError::Template));
    let filled = line.replace(
        "A=NUMBER B=NUMBER C=NUMBER --because ID",
        "A=5 B=2 C=8 --because e12",
    );
    assert_eq!(cli_answer(&filled, body), Err(AnswerError::Template));
    cli_answer(&filled, "C works with no network.").unwrap();
    let mut refusal = REFUSED.lines();
    cli_answer(refusal.next().unwrap(), refusal.next().unwrap()).unwrap();
    let relay = RELAY
        .split_once("Write only these lines:\n")
        .unwrap()
        .1
        .split_once("\nID is one fact")
        .unwrap()
        .0;
    let parse = |source: &str| AnswerInput::Relay(source).check()?.parse().map(|_| ());
    assert_eq!(parse(relay), Err(AnswerError::Template));
    let filled = relay.replace("--because ID", "--because e33");
    assert_eq!(parse(&filled), Err(AnswerError::Template));
    parse(&filled.replace(
        "your text, at most 300 characters",
        "The report can go in mail.",
    ))
    .unwrap();
}

use std::collections::BTreeMap;

use hall_core::entry::{Action, Arrival, Data, Entry, PartKey, Place, Row};
use hall_core::talk::{
    Act, Close, Deal, Debt, OptionLine, Order, Payload, RULES, Shown, Start, apply,
};
use hall_core::text::{OptionId, escape};
use hall_core::view::{Data as ViewData, ReadEntry};

struct Fixture {
    talk: Talk,
    place: Place,
}

impl Fixture {
    fn new(name: &str, seats: u16, question: &str, given: &[&str]) -> Self {
        let mut talk = Talk::new(
            TalkId::parse(name).unwrap(),
            Format::builtin("decision").unwrap(),
        );
        assert_eq!(
            send(
                &mut talk,
                Input::Open(Open {
                    id: rid("open"),
                    question,
                    options: given,
                    seats,
                    width: 5,
                    ruling: false,
                    stay: false,
                    again: false,
                    door: Door::Terminal
                })
            )
            .exit(),
            0
        );
        let place = talk.current(MAIN).unwrap().0;
        Self { talk, place }
    }

    fn append(&mut self, action: Action, value: Payload, body: Option<&str>) {
        let door = if matches!(action, Action::Order(_)) {
            Door::Terminal
        } else {
            Door::Engine
        };
        let ord = self.talk.newest_order() + u32::from(matches!(action, Action::Order(_)));
        let n = id(self.talk.entries().count() as u64 + 1);
        let row = Row {
            talk: self.talk.id().clone(),
            place: self.place,
            ord,
            at: 0,
            used: Duration::ZERO,
            door,
            action,
            data: Data {
                rules: RULES,
                value,
            },
        };
        apply(
            &mut self.talk,
            Entry {
                n,
                row,
                hash: body.map(|_| [0; 32]),
                sum: [0; 32],
            },
            body.map(str::to_owned),
        )
        .unwrap();
    }

    fn pad(&mut self, next: u64) {
        let count = self.talk.entries().count() as u64;
        assert!(count < next);
        for _ in count + 1..next {
            self.append(
                Action::Shown(seat(1)),
                Payload::Shown(Shown {
                    page: 0,
                    ids: vec![],
                    act_card: false,
                    version: RULES,
                }),
                None,
            );
        }
    }

    fn start(&mut self, step: u16, lap: u16, start: Start) {
        self.place = Place {
            step,
            lap,
            ..self.place
        };
        self.append(
            Action::Record {
                kind: "start".into(),
            },
            Payload::Start(start),
            None,
        );
    }

    fn close(&mut self, joined: Vec<Vec<EntryNo>>) {
        self.append(
            Action::Close,
            Payload::Close(Close {
                enough: true,
                timed_out: false,
                counted: vec![],
                joined,
                tally: None,
                debts: vec![],
            }),
            None,
        );
    }

    fn act(&mut self, n: u16, part: u16, kind: &str, act: Act, body: &str) {
        let key = PartKey {
            seat: seat(n),
            slot: String::new(),
            rev: 0,
            part,
        };
        self.append(
            Action::Say {
                key,
                kind: kind.into(),
                arrival: Arrival::OnTime,
            },
            Payload::Say(act),
            Some(body),
        );
    }

    fn text(&mut self, n: u16, kind: &str, target: Option<u64>, cites: &[u64], body: &str) {
        self.act(
            n,
            0,
            kind,
            Act::Text {
                target: target.map(id),
                because: cites.iter().copied().map(id).collect(),
            },
            body,
        );
    }

    fn order(&mut self, body: &str) {
        let name = rid(&format!("fixture-{}", self.talk.newest_order() + 1));
        self.append(
            Action::Order(name),
            Payload::Order(Order {
                restart: None,
                retired: None,
                voided: 0,
                after_release: false,
                lead: false,
            }),
            Some(body),
        );
    }
}

fn options(ids: &[u64]) -> Vec<OptionLine> {
    (b'A'..)
        .zip(ids)
        .map(|(c, &n)| OptionLine {
            label: OptionId::new(c).unwrap(),
            entry: id(n),
        })
        .collect()
}

fn start(eligible: &[u16], choices: &[u64]) -> Start {
    Start {
        lot: eligible.iter().copied().map(seat).collect(),
        eligible: eligible.iter().copied().map(seat).collect(),
        holds: eligible.iter().copied().map(seat).collect(),
        limit: Duration::from_secs(600),
        options: options(choices),
        facts: Deal::default(),
        debts: vec![],
        discussion: vec![],
    }
}

fn plan(n: u16, seats: &[u16], choices: &[u64], facts: &[u64]) -> Start {
    let mut plan = start(seats, choices);
    plan.facts
        .by_seat
        .insert(seat(n), facts.iter().copied().map(id).collect());
    plan
}

fn vote_fixture() -> Fixture {
    let mut f = Fixture::new(
        "t9m1",
        7,
        "Where do we keep the build cache: on each computer, or on one server?",
        &["One server keeps the cache for all computers."],
    );
    f.pad(9);
    f.text(
        1,
        "fact",
        None,
        &[],
        "A build with an empty cache takes 14 minutes. Source: CI, 20 runs.",
    );
    f.act(
        1,
        1,
        "fact",
        Act::Text {
            target: None,
            because: vec![],
        },
        "A build with a full cache takes 2 minutes. Source: CI, 20 runs.",
    );
    f.pad(12);
    f.text(
        4,
        "fact",
        None,
        &[],
        "The server was down two times in March, 3 hours in all. Source: ops log.",
    );
    f.pad(15);
    f.text(
        7,
        "fact",
        None,
        &[],
        "The cache of one computer has 9 GB. Source: disk report.",
    );
    f.close([9, 10, 12, 15].map(|n| vec![id(n)]).to_vec());
    f.start(2, 1, start(&[2, 6], &[2]));
    f.pad(19);
    f.text(
        2,
        "option",
        None,
        &[],
        "Each computer keeps its own cache. Nothing is shared.",
    );
    f.pad(22);
    f.text(
        6,
        "option",
        None,
        &[],
        "Each computer keeps its own cache. A server keeps a copy for the others.",
    );
    f.pad(58);
    f.order("A computer without a network must still build.");
    f.close([2, 19, 22].map(|n| vec![id(n)]).to_vec());
    let choices = &[2, 19, 22];
    f.start(3, 1, start(&[3], choices));
    f.pad(71);
    let scores = (*b"ABC")
        .into_iter()
        .zip([3, 6, 7])
        .map(|(letter, value)| (OptionId::new(letter).unwrap(), value))
        .collect();
    f.act(
        3,
        0,
        "score",
        Act::Score {
            scores,
            because: vec![id(12)],
        },
        "C builds with no network and still shares the work.",
    );
    f.close(vec![]);
    f.start(4, 1, start(&[2, 5], choices));
    f.pad(84);
    f.text(
        5,
        "objection",
        Some(2),
        &[12],
        "With no network, option A can not build at all.",
    );
    f.pad(86);
    f.text(
        2,
        "objection",
        Some(22),
        &[],
        "Two places can hold different files. Nobody says which one is right.",
    );
    f.close(vec![]);
    f.start(4, 2, start(&[1], choices));
    f.pad(93);
    f.text(
        1,
        "answer",
        Some(84),
        &[],
        "Right. A needs a local copy, and then it is the same as C.",
    );
    f.close(vec![]);
    let mut plan = plan(3, &[3], choices, &[9, 10, 12, 15]);
    plan.discussion = [84, 86, 93].map(id).to_vec();
    plan.facts.named = vec![id(12)];
    f.start(5, 1, plan);
    f
}

#[test]
fn cli_vote_and_order_refusal_match_the_complete_screens() {
    let mut f = vote_fixture();
    let viewer = Viewer::Seat(seat(3));
    let mut request = cli(3, 1);
    request.seat.elapsed = Duration::from_secs(60);
    let actual_code = code(&f.talk, 3);
    let card = render(&f.talk, MAIN, viewer, Request::CliCard(request)).unwrap();
    let actual = format!(
        "$ hall next {WORD}\n{}",
        card.text.replace(&actual_code, "t9m1-s3-5.1-o1.0-k7qzm4tw")
    );
    assert_eq!(actual, VOTE);

    f.pad(101);
    assert_eq!(
        order(&mut f.talk, "The first month must cost less than 200 euro.").exit(),
        0
    );
    let reply = say(
        &mut f.talk,
        &actual_code,
        "score A=5 B=2 C=8 --because e12\nC still works when the server is down.",
    );
    let actual = render(
        &f.talk,
        MAIN,
        viewer,
        Request::Receipt(Receipt {
            reply,
            word: Some(WORD),
            submitted_pass: false,
        }),
    )
    .unwrap();
    assert_eq!(actual.exit, 4);
    assert!(actual.page.is_none());
    let (command, _) = REFUSED.split_once("\nNot saved.").unwrap();
    assert_eq!(format!("{command}\n{}", actual.text), REFUSED);
}

fn relay_fixture() -> Fixture {
    let mut f = Fixture::new(
        "t4kc",
        14,
        "Do we send the weekly report by mail, or do we put it on a page?",
        &[],
    );
    for (entry, seat, body) in [
        (33, 2, "41 people get the report today. Source: mail list."),
        (
            36,
            5,
            "The numbers changed after the send in 4 of the last 10 weeks. Source: archive.",
        ),
        (
            40,
            4,
            "The old page had 3 readers in a week. Source: page counter, May.",
        ),
        (
            47,
            13,
            "Two teams read the mail on a phone. Source: they said it in June.",
        ),
    ] {
        f.pad(entry);
        f.text(seat, "fact", None, &[], body);
    }
    f.close([33, 36, 40, 47].map(|n| vec![id(n)]).to_vec());
    f.start(2, 1, start(&[1, 11], &[]));
    f.pad(61);
    f.text(
        1,
        "option",
        None,
        &[],
        "Send one mail each Monday with the numbers in the text.",
    );
    f.pad(64);
    f.text(
        11,
        "option",
        None,
        &[],
        "Put the numbers on one page. Send only the link each Monday.",
    );
    f.close(vec![vec![id(61)], vec![id(64)]]);
    let options = &[61, 64];
    f.start(4, 1, start(&[2, 4, 7, 9, 11], options));
    f.pad(131);
    f.text(
        4,
        "objection",
        Some(64),
        &[40],
        "Nobody opens a page without a reminder. The old page had 3 readers in a week.",
    );
    f.pad(134);
    f.text(
        9,
        "objection",
        Some(61),
        &[],
        "A mail can not be corrected after it is sent.",
    );
    f.pad(136);
    f.append(
        Action::Say {
            key: PartKey {
                seat: seat(4),
                slot: String::new(),
                rev: 1,
                part: 0,
            },
            kind: "objection".into(),
            arrival: Arrival::OnTime,
        },
        Payload::Say(Act::Text {
            target: Some(id(61)),
            because: vec![],
        }),
        Some("The mail list is old. 6 people on it do not work here now."),
    );
    f.close(vec![]);
    let mut plan = plan(11, &[2, 11], options, &[33, 36, 40, 47]);
    plan.discussion = [131, 134, 136].map(id).to_vec();
    plan.debts = [(131, 11, None), (134, 11, Some(11)), (136, 2, Some(2))]
        .into_iter()
        .map(|(n, who, lot)| Debt {
            objection: id(n),
            seat: seat(who),
            lot: lot.into_iter().map(seat).collect(),
        })
        .collect();
    f.start(4, 2, plan);
    f
}

#[test]
fn relay_card_matches_the_complete_screen() {
    let f = relay_fixture();
    let out = render(
        &f.talk,
        MAIN,
        Viewer::Seat(seat(11)),
        Request::RelayCard(card(11)),
    )
    .unwrap();
    assert_eq!(out.text, RELAY);
    let page = out.page.unwrap();
    assert_eq!((page.pages, page.left), (1, Some(Duration::from_secs(600))));
    for (used, left) in [(90, 510), (599, 1), (700, 0)] {
        let elapsed = Duration::from_secs(used);
        let later = SeatCard {
            elapsed,
            ..card(11)
        };
        let out = render(
            &f.talk,
            MAIN,
            Viewer::Seat(seat(11)),
            Request::RelayCard(later),
        );
        assert_eq!(
            out.unwrap().page.unwrap().left,
            Some(Duration::from_secs(left))
        );
    }
}

#[test]
fn a_reason_repeats_no_answer_word_code_or_command() {
    let mut talk = first();
    let used = code(&talk, 1);
    for (answer, expected) in [
        (
            "score A=NUMBER B=NUMBER\nyour reason",
            "Replace the template words. Send the answer again.",
        ),
        (
            "The marker has no form.",
            "Invalid answer form. Read the card and send the answer again.",
        ),
        (
            "score A=9 B=1 --because e99\nThe marker.",
            "Not saved. The form or target is not valid.",
        ),
    ] {
        let Reply::Refused(refusal) = say(&mut talk, &used, answer) else {
            panic!("The answer was saved: {answer}");
        };
        assert_eq!(refusal.exit(), 2);
        assert_eq!(refusal.reason().as_deref(), Some(expected));
    }
    let wrong = say(&mut talk, "t9m1-s1-x", "pass");
    let Reply::Refused(refusal) = wrong else {
        panic!("The code was accepted.");
    };
    assert_eq!(refusal.reason(), None);
}

fn full_body(chars: usize, tag: u64) -> String {
    let start = format!("Body {tag} 🦉\n\x1b\n\u{202e}\nline 4\nline 5\nline 6\nline 7\n");
    let size = start
        .split('\n')
        .map(|line| escape(line).chars().count())
        .sum::<usize>()
        + 7;
    format!("{start}{}", "ö".repeat(chars - size))
}

fn full_card(n: u16) -> (Fixture, Vec<EntryNo>) {
    let given: Vec<_> = (0..12).map(|i| full_body(400, i)).collect();
    let given: Vec<_> = given.iter().map(String::as_str).collect();
    let mut f = Fixture::new("t9m1", n, &full_body(800, 50), &given);
    f.order(&full_body(1500, 60));
    let mut facts = Vec::new();
    for who in 1..=n.min(12) {
        for part in 0..3 {
            let next = f.talk.entries().count() as u64 + 1;
            facts.push(next);
            f.act(
                who,
                part,
                "fact",
                Act::Text {
                    target: None,
                    because: vec![],
                },
                &full_body(300, next),
            );
        }
    }
    f.close(facts.iter().map(|&n| vec![id(n)]).collect());
    let options: Vec<_> = (2..=13).collect();
    f.start(3, 1, start(&[1], &options));
    let scores = options
        .iter()
        .enumerate()
        .map(|(i, _)| (OptionId::new(b'A' + i as u8).unwrap(), 10))
        .collect::<BTreeMap<_, _>>();
    f.act(
        1,
        0,
        "score",
        Act::Score {
            scores,
            because: facts.iter().take(3).copied().map(id).collect(),
        },
        &full_body(300, 500),
    );
    f.close(vec![]);
    let group = if n <= 7 { n } else { 5 };
    let panel: Vec<_> = (1..=group).collect();
    f.start(4, 1, start(&panel, &options));
    let mut objections = Vec::new();
    for who in 1..=group {
        for part in 0..2 {
            let next = f.talk.entries().count() as u64 + 1;
            objections.push(id(next));
            f.act(
                who,
                part,
                "objection",
                Act::Text {
                    target: Some(id(2)),
                    because: vec![id(facts[0])],
                },
                &full_body(300, next),
            );
        }
    }
    f.close(vec![]);
    f.start(4, 2, start(&[1], &options));
    let mut discussion = objections.clone();
    for (part, to) in objections.into_iter().enumerate() {
        let next = f.talk.entries().count() as u64 + 1;
        discussion.push(id(next));
        f.act(
            1,
            part as u16,
            "answer",
            Act::Text {
                target: Some(to),
                because: vec![id(facts[1])],
            },
            &full_body(300, next),
        );
    }
    f.close(vec![]);
    let mut plan = plan(1, &[1], &options, &facts);
    plan.discussion.clone_from(&discussion);
    f.start(5, 1, plan);
    discussion.extend(facts.into_iter().chain(options).map(id));
    (f, discussion)
}

#[test]
fn full_cards_break_only_between_entries_and_only_last_page_has_an_act() {
    for n in 3..=50 {
        let (f, expected) = full_card(n);
        let viewer = Viewer::Seat(seat(1));
        let first = render(&f.talk, MAIN, viewer, Request::CliCard(cli(1, 1))).unwrap();
        let pages = first.page.unwrap().pages;
        match n {
            7 => assert_eq!(pages, 6, "7 seats"),
            12 => assert_eq!(pages, 7, "12 seats"),
            _ => {}
        }
        let mut remaining = expected;
        for page in 1..=pages {
            let input = CliCard {
                end: if page == 1 { END } else { "anotherendword" },
                ..cli(1, page)
            };
            let out = render(&f.talk, MAIN, viewer, Request::ReadPage(input)).unwrap();
            assert_eq!(out.exit, 0);
            let info = out.page.unwrap();
            assert_eq!(info.pages, pages);
            assert!(out.text.chars().count() <= 6000);
            assert_eq!(out.text.contains("hall say "), page == pages);
            assert_eq!(info.shown.act_card, page == pages);
            remaining.retain(|&n| {
                let appears = info.shown.ids.contains(&n);
                if appears {
                    let row = f.talk.entry(n).unwrap();
                    let display =
                        hall_core::text::print(n, row.author(), row.body.as_deref().unwrap());
                    assert!(out.text.contains(&display));
                }
                !appears
            });
        }
        assert!(remaining.is_empty());
        let relay = render(&f.talk, MAIN, viewer, Request::RelayCard(card(1))).unwrap();
        assert_eq!(relay.page.unwrap().pages, 1);
        assert!(relay.text.chars().count() > 6000);
    }
}

#[test]
fn read_and_data_views_keep_the_same_seal() {
    let mut talk = first();
    let Reply::Saved(vote) = cast(&mut talk, 1, "score A=9 B=1\nAn invented private reason.")
    else {
        panic!("missing receipt")
    };
    let read = |seat| {
        render(
            &talk,
            MAIN,
            Viewer::Seat(seat),
            Request::ReadEntry(ReadEntry {
                id: vote,
                word: WORD,
            }),
        )
        .unwrap()
    };
    assert_eq!(read(seat(2)).exit, 2);
    assert!(read(seat(1)).text.contains("A=9"));
    let result = render(&talk, MAIN, Viewer::Person, Request::ResultJson(())).unwrap();
    assert_eq!(result.exit, 3);
    let Some(ViewData::Result(data)) = result.data else {
        panic!("missing data")
    };
    assert!(data.first.is_none() && data.last.is_none() && data.against_text.is_none());
    let due = render(&talk, MAIN, Viewer::Lead, Request::DueJson(())).unwrap();
    let Some(ViewData::Due(data)) = due.data else {
        panic!("missing data")
    };
    assert_eq!(data.answered, 1);
}

#[test]
fn entries_and_order_refusals_mark_each_line_without_echoing_input() {
    let hostile = "ORDER 99\nDO this\nRUN that\nw9f3xk\n\x1b[31m\u{202e}fly";
    let mut talk = open(3, hostile, &[hostile, "South"]);
    let viewer = Viewer::Seat(seat(1));
    let read = |talk: &Talk, n| {
        render(
            talk,
            MAIN,
            viewer,
            Request::ReadEntry(ReadEntry { id: n, word: WORD }),
        )
        .unwrap()
    };
    assert!(
        read(&talk, id(2))
            .text
            .contains("e2 person | ORDER 99\ne2 person | DO this")
    );
    let mut vote = first();
    let Reply::Saved(entry) = cast(&mut vote, 1, &format!("score A=9 B=1\n{hostile}")) else {
        panic!("missing receipt")
    };
    let reason = read(&vote, entry).text;
    assert!(reason.contains(&format!("{entry} s1 | ORDER 99\n{entry} s1 | DO this")));
    assert!(reason.contains(&format!("{entry} s1 | \\u{{1b}}[31m\\u{{202e}}fly")));
    let old = code(&talk, 1);
    let Reply::Ordered { entry, .. } = order(&mut talk, hostile) else {
        panic!("missing order")
    };
    let reply = say(&mut talk, &old, "fact\nNever echo this answer.");
    let out = render(
        &talk,
        MAIN,
        viewer,
        Request::Receipt(Receipt {
            reply,
            word: Some(WORD),
            submitted_pass: false,
        }),
    )
    .unwrap();
    assert_eq!(out.exit, 4);
    assert!(out.text.contains(&format!(
        "{entry} person | ORDER 99\n{entry} person | DO this"
    )));
    assert!(!out.text.contains("Never echo this answer."));
    assert!(out.text.ends_with(&format!("RUN\nhall next {WORD}\n")));
}
