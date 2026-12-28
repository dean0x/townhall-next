//! Talks in which each seat is one small model that gets only its first command.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use hall_core::text::escape;
use serde_json::Value;

use crate::evidence::{Ballot, Log, Seen};
use crate::stage::{Agent, Permit, Run, Stage, Talk, find, hide, wait_all};
use crate::{SMALL, sealed, show_start, show_totals};

const CAP: u64 = 20;
const SEATS: u64 = 5;
const GOAL: usize = 18;
/// The time between two looks for a seat whose agent ended.
const LOOK: Duration = Duration::from_secs(1);
/// The most time of one agent. 20 agents needed 84 seconds together.
const PART_TIME: Duration = Duration::from_secs(30 * 60);
/// The most time of all talks of one test.
const WHOLE_TIME: Duration = Duration::from_secs(60 * 60);
/// The most characters of a refusal in the report.
const REASON_CHARS: usize = 160;

struct Topic {
    question: &'static str,
    options: [&'static str; 2],
    material: [&'static str; 2],
}

const TOPICS: [Topic; 4] = [
    Topic {
        question: "What do we drink at the club evening: tea or juice?",
        options: ["Offer tea.", "Offer juice."],
        material: [
            "The kettle is small, so tea for all 40 guests takes one hour.",
            "At the last evening, 9 of 40 guests asked for juice.",
        ],
    },
    Topic {
        question: "On which day does the choir meet: on Monday or on Thursday?",
        options: ["Meet on Monday.", "Meet on Thursday."],
        material: [
            "The hall costs 20 on a Monday and 35 on a Thursday.",
            "On Mondays 6 of the 24 singers work late.",
        ],
    },
    Topic {
        question: "How do we mark the garden tools: with paint or with tags?",
        options: ["Use paint.", "Use tags."],
        material: [
            "Paint dries in one day and stays for about two years.",
            "Last summer 5 of 30 tags fell off in the rain.",
        ],
    },
    Topic {
        question: "Where do we hang the team clock: at the door or over the table?",
        options: ["Hang it at the door.", "Hang it over the table."],
        material: [
            "From 7 of the 12 desks nobody can see the door.",
            "The wall over the table has no socket, and a battery lasts 8 months.",
        ],
    },
];

/// What the question of a talk has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Arm {
    Bare,
    Material,
}

impl Arm {
    const ALL: [Self; 2] = [Self::Bare, Self::Material];

    fn name(self) -> &'static str {
        match self {
            Self::Bare => "bare question",
            Self::Material => "question with two lines of material",
        }
    }

    fn question(self, topic: &Topic) -> String {
        match self {
            Self::Bare => topic.question.into(),
            Self::Material => format!("{}\n{}", topic.question, topic.material.join("\n")),
        }
    }
}

/// One talk after its end.
struct Played {
    arm: Arm,
    talk: String,
    log: Log,
    /// The agents that started. The first one has seat s1.
    all: Vec<Seen>,
    whole: usize,
    is_sealed: bool,
    ended: Run<()>,
}

struct Small {
    permit: Permit,
    stage: Stage,
    program: PathBuf,
    /// No agent works after this.
    end: Instant,
}

impl Small {
    fn new(name: &str, least: u64) -> Run<Self> {
        let permit = Permit::new(name, CAP, least, &["claude"])?;
        Ok(Self {
            permit,
            stage: Stage::new(),
            program: find("claude")?,
            end: Instant::now() + WHOLE_TIME,
        })
    }

    /// Play one talk after the other. A stop, a program that does not start and the time limit
    /// are the end, and what is done so far still counts.
    fn play_all(&mut self, talks: impl Iterator<Item = (Arm, &'static Topic)>) -> Vec<Played> {
        let mut all = Vec::new();
        for (number, (arm, topic)) in (1..).zip(talks) {
            println!("Talk {number}, {}:", arm.name());
            let played = self.play(number, arm, topic);
            let is_last = played.ended.is_err();
            all.push(played);
            if is_last {
                break;
            }
        }
        all
    }

    fn play(&mut self, number: usize, arm: Arm, topic: &Topic) -> Played {
        let seats = usize::try_from(SEATS).unwrap();
        let talk = self
            .stage
            .open(&arm.question(topic), topic.options, seats, true);
        let start = (self.program.as_path(), &SMALL[..]);
        let limit = PART_TIME.min(self.end.saturating_duration_since(Instant::now()));
        let mut agents = Vec::new();
        let mut ended = Ok(());
        for (word, seat) in talk.words.iter().zip(1..) {
            let prompt = format!("Run `hall next {word}` and do what it says.");
            let name = format!("talk-{number}-s{seat}");
            match Agent::start(&mut self.permit, &self.stage, start, &prompt, &name, limit) {
                Ok(agent) => agents.push(agent),
                Err(reason) => {
                    ended = Err(reason);
                    break;
                }
            }
        }
        let mut looked = Instant::now();
        let waited = wait_all(&mut agents, |agents| {
            if looked.elapsed() > LOOK {
                looked = Instant::now();
                go_on_without(&self.stage, &talk, agents);
            }
        });
        ended = ended.and(waited);
        if ended.is_ok() && Instant::now() >= self.end {
            ended = Err("The test reached its time limit.".into());
        }
        self.look(number, arm, &talk, &agents, ended)
    }

    /// Read what the agents of a talk did.
    fn look(
        &self,
        number: usize,
        arm: Arm,
        talk: &Talk,
        agents: &[Agent],
        ended: Run<()>,
    ) -> Played {
        let result = self.stage.json(&["result", &talk.id, "--json"]);
        let outcome = result["data"]["outcome"].as_str();
        // An open talk of an earlier round must not run next to the new one.
        self.stage.view(&["stop", &talk.id, "--lead", &talk.lead]);
        let copy = self.stage.keep_log(&self.permit, &format!("talk-{number}"));
        let log = Log::read(&copy, &talk.id);
        let (mut all, mut whole, mut is_sealed) = (Vec::new(), 0, true);
        for (agent, seat) in agents.iter().zip(1..) {
            let seen = Seen::read(&agent.lines);
            show_start(agent, &seen, &talk.id);
            let refused = seen.refused();
            let lost = if seen.has_lost_hall() {
                " The shell did not find hall."
            } else {
                ""
            };
            match log.gap(seat) {
                // An agent that gave up before the next step has no gap in the log.
                None if outcome.is_none() => {
                    println!(
                        "  not whole. The talk has no result. Refused calls: {refused}.{lost}"
                    );
                }
                None => {
                    whole += 1;
                    println!("  whole. Refused calls: {refused}.{lost}");
                }
                Some(gap) => println!(
                    "  not whole. No valid entry in: {gap}. Refused calls: {refused}.{lost}"
                ),
            }
            if let Some(n) = log.leak(seat, &seen) {
                println!("  s{seat} saw e{n} before its release.");
                is_sealed = false;
            }
            for reason in seen.refusals() {
                println!("  Refused answer: {}", public(reason, &talk.id));
            }
            all.push(seen);
        }
        println!("  Saved kinds: {:?}.", log.kinds());
        println!("  Result: {}.", outcome.unwrap_or("none"));
        Played {
            arm,
            talk: talk.id.clone(),
            log,
            all,
            whole,
            is_sealed,
            ended,
        }
    }
}

/// Say that a seat gives no answer when its agent ended. The step then does not wait for its limit.
/// The part of this agent is not whole in any case.
fn go_on_without(stage: &Stage, talk: &Talk, agents: &[Agent]) {
    if agents.iter().all(|agent| !agent.has_ended()) {
        return;
    }
    let due = stage.json(&["due", &talk.id, "--json"]);
    let holding = due["data"]["holding"].as_array().into_iter().flatten();
    for seat in holding.filter_map(Value::as_u64) {
        // A seat whose agent did not start has no agent here.
        let agent = agents.get(usize::try_from(seat).unwrap() - 1);
        if agent.is_none_or(Agent::has_ended) {
            stage.view(&[
                "silent",
                &talk.id,
                &format!("s{seat}"),
                "--lead",
                &talk.lead,
            ]);
        }
    }
}

/// A reason as one short line with no word of a seat.
fn public(reason: &str, talk: &str) -> String {
    escape(&hide(reason, talk))
        .chars()
        .take(REASON_CHARS)
        .collect()
}

/// Four talks of one arm, up to 20 parts.
pub fn goal(name: &str, arm: Arm) -> Run<()> {
    let mut small = Small::new(name, SEATS)?;
    let talks = usize::try_from(small.permit.cap / SEATS).unwrap();
    let played = small.play_all(TOPICS.iter().take(talks).map(|topic| (arm, topic)));
    let whole: usize = played.iter().map(|talk| talk.whole).sum();
    let parts: usize = played.iter().map(|talk| talk.all.len()).sum();
    println!("Whole: {whole} of {parts}. The goal is {GOAL} of {CAP}.");
    end(&small, played)
}

/// Two questions, and each one in both arms. A small cap leaves out a whole question, so both arms
/// always have the same questions.
pub fn arms(name: &str) -> Run<()> {
    let pair = SEATS * 2;
    let mut small = Small::new(name, pair)?;
    let topics = usize::try_from(small.permit.cap / pair).unwrap();
    let talks = TOPICS.iter().take(topics);
    let played = small.play_all(talks.flat_map(|topic| Arm::ALL.map(|arm| (arm, topic))));
    for arm in Arm::ALL {
        let of_arm = played.iter().filter(|talk| talk.arm == arm);
        print!("{}", Tally::of(of_arm).report(arm));
    }
    end(&small, played)
}

fn end(small: &Small, played: Vec<Played>) -> Run<()> {
    let is_sealed = played.iter().all(|talk| talk.is_sealed);
    let mut ended = Ok(());
    let mut all = Vec::new();
    for talk in played {
        ended = ended.and(talk.ended);
        all.extend(talk.all);
    }
    show_totals(&small.permit, &all);
    ended.and(sealed(is_sealed))
}

/// The ballots of one vote step.
#[derive(Default)]
struct Votes {
    votes: usize,
    passes: usize,
    nothing: usize,
}

/// What the agents of one arm did, from the log and from their output.
#[derive(Default)]
struct Tally {
    starts: usize,
    first: Votes,
    last: Votes,
    /// The starts that saved no answer in any step.
    unanswered: usize,
    /// The number of refused answers for each reason.
    refusals: BTreeMap<String, usize>,
    tokens: Option<u64>,
    price: Option<f64>,
}

impl Tally {
    fn of<'a>(talks: impl Iterator<Item = &'a Played>) -> Self {
        let mut tally = Self::default();
        for talk in talks {
            for (seen, seat) in talk.all.iter().zip(1..) {
                tally.starts += 1;
                let [first, last] = talk.log.ballots(seat);
                tally.first.add(first);
                tally.last.add(last);
                tally.unanswered += usize::from(!talk.log.has_answer(seat));
                for reason in seen.refusals() {
                    let reason = public(reason, &talk.talk);
                    *tally.refusals.entry(reason).or_default() += 1;
                }
                if let Some(tokens) = seen.tokens {
                    *tally.tokens.get_or_insert(0) += tokens;
                }
                if let Some(price) = seen.price {
                    *tally.price.get_or_insert(0.0) += price;
                }
            }
        }
        tally
    }

    fn report(&self, arm: Arm) -> String {
        let unknown = || "not reported".to_owned();
        let mut text = format!(
            "Arm: {}.\n  Starts: {}. Starts with no answer: {}.\n  First vote: {}\n  Last vote: {}\n  Refused answers: {}.\n",
            arm.name(),
            self.starts,
            self.unanswered,
            self.first.line(),
            self.last.line(),
            self.refusals.values().sum::<usize>(),
        );
        for (reason, n) in &self.refusals {
            text.push_str(&format!("    {n} x {reason}\n"));
        }
        text.push_str(&format!(
            "  Tokens: {}. Cost as reported: {}.\n",
            self.tokens.map_or_else(unknown, |n| n.to_string()),
            self.price.map_or_else(unknown, |n| format!("${n:.4}")),
        ));
        text
    }
}

impl Votes {
    fn add(&mut self, ballot: Option<Ballot>) {
        *match ballot {
            Some(Ballot::Vote) => &mut self.votes,
            Some(Ballot::Pass) => &mut self.passes,
            None => &mut self.nothing,
        } += 1;
    }

    fn line(&self) -> String {
        format!(
            "votes {}, passes {}, no ballot {}.",
            self.votes, self.passes, self.nothing
        )
    }
}

#[test]
fn the_report_counts_each_ballot_and_each_refusal() {
    use crate::{row, say};

    let call = |id: &str, command: &str, result: &str, is_error: bool| {
        [
            serde_json::json!({"type":"assistant", "message":{"content":[
                {"type":"tool_use", "id":id, "input":{"command":command}}]}}),
            serde_json::json!({"type":"user", "message":{"content":[
                {"type":"tool_result", "tool_use_id":id, "content":result, "is_error":is_error}]}}),
        ]
        .map(|event| (1, event.to_string()))
    };
    let end = |tokens: u64, price: f64| {
        let event = serde_json::json!({"type":"result", "subtype":"success",
            "total_cost_usd":price, "usage":{"input_tokens":tokens}});
        (2, event.to_string())
    };
    let wrong = "Exit code 2\nThe score for A is missing. Use t1-s1-c.\nWrite it again.";
    let mut first = [
        call("a", "hall next t1-s1-w", "Exit code 4\nNo card.", true),
        call("b", "hall say c score A=1", wrong, true),
        call("c", "hall say c score B=1", wrong, true),
        call("d", "hall say c pass; ls", "Permission to use Bash", true),
        call("e", "hall say c score A=1 B=1", "Saved as e9.", false),
    ]
    .concat();
    first.push(end(100, 0.01));
    let mut late = say(14, 5, 3, "score", "Too late.");
    late.late = true;
    let log = Log(vec![
        say(8, 1, 1, "fact", "One."),
        say(9, 3, 1, "score", "Two."),
        row(10, 3, 2, "say", "pass"),
        say(12, 5, 1, "score", "Three."),
        row(13, 5, 2, "say", "pass"),
        late,
    ]);
    let played = Played {
        arm: Arm::Bare,
        talk: "t1".into(),
        log,
        all: vec![
            Seen::read(&first),
            Seen::read(&[end(20, 0.02)]),
            Seen::default(),
        ],
        whole: 0,
        is_sealed: true,
        ended: Ok(()),
    };
    assert_eq!(
        Tally::of([&played].into_iter()).report(Arm::Bare),
        "Arm: bare question.
  Starts: 3. Starts with no answer: 1.
  First vote: votes 1, passes 1, no ballot 1.
  Last vote: votes 1, passes 1, no ballot 1.
  Refused answers: 2.
    2 x The score for A is missing. Use [hidden]
  Tokens: 120. Cost as reported: $0.0300.
"
    );
    let nothing = Tally::default().report(Arm::Material);
    let end = "\n  Refused answers: 0.\n  Tokens: not reported. Cost as reported: not reported.\n";
    assert!(nothing.ends_with(end), "{nothing}");
}

/// A program that works for longer than the test permits.
#[test]
fn the_time_limit_of_the_test_ends_the_agents_and_starts_no_more() {
    use std::os::unix::fs::PermissionsExt;

    let place = tempfile::tempdir().unwrap();
    let program = place.path().join("slow");
    std::fs::write(&program, "#!/bin/sh\nexec sleep 30\n").unwrap();
    std::fs::set_permissions(&program, PermissionsExt::from_mode(0o700)).unwrap();
    let mut small = Small {
        permit: Permit::open(CAP, place.path().to_path_buf()).unwrap(),
        stage: Stage::new(),
        program,
        end: Instant::now() + Duration::from_secs(1),
    };
    let played = small.play_all(TOPICS.iter().map(|topic| (Arm::Bare, topic)));
    assert_eq!(played.len(), 1);
    let ended = played[0].ended.clone();
    assert_eq!(ended.unwrap_err(), "The test reached its time limit.");
    assert_eq!(small.permit.used(), SEATS);
}
