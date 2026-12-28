//! What an agent did, read from its output and from the log, and never from its own words.

use std::collections::BTreeMap;

use hall_core::entry::Data;
use hall_core::talk::Payload;
use rusqlite::Connection;
use serde_json::Value;

/// The steps of a decision, and whether each one is a vote.
const STEPS: [(&str, bool); 5] = [
    ("facts", false),
    ("options", false),
    ("first vote", true),
    ("objections", false),
    ("last vote", true),
];
/// This step is open. Each other one is sealed until it closes, and a vote until the result.
const DISCUSSION: u16 = 4;
const FIRST_VOTE: u16 = 3;
const LAST_VOTE: u16 = 5;
/// Shorter lines can be equal by chance.
const TELLING: usize = 16;

#[derive(Default)]
pub struct Call {
    id: String,
    pub command: String,
    /// The time, the text, and whether it is an error.
    result: Option<(i64, String, bool)>,
    denied: bool,
}

impl Call {
    fn text(&self) -> &str {
        self.result.as_ref().map_or("", |(_, text, _)| text)
    }

    fn is_refused(&self) -> bool {
        let error = matches!(self.result, Some((_, _, true)));
        self.denied || (error && self.text().starts_with("Permission to use"))
    }

    /// Why the hall refused the answer of this call. Claude Code puts the exit code on a line
    /// before the text of the program.
    fn refusal(&self) -> Option<&str> {
        let is_error = matches!(self.result, Some((_, _, true)));
        if !is_error || !self.command.contains("hall say") || self.is_refused() || self.is_lost() {
            return None;
        }
        let mut lines = self.text().lines().map(str::trim);
        lines.find(|line| !line.is_empty() && !line.starts_with("Exit code "))
    }

    /// The shell found no hall. This says nothing about the permission rule.
    fn is_lost(&self) -> bool {
        [
            "hall: command not found",
            "command not found: hall",
            "hall: not found",
        ]
        .iter()
        .any(|text| self.text().contains(text))
    }
}

/// The events of one Claude Code start.
#[derive(Default)]
pub struct Seen {
    pub calls: Vec<Call>,
    pub model: Option<String>,
    pub tokens: Option<u64>,
    pub price: Option<f64>,
    pub end: Option<String>,
}

impl Seen {
    pub fn read(lines: &[(i64, String)]) -> Self {
        let mut seen = Self::default();
        for (at, line) in lines {
            if let Ok(event) = serde_json::from_str::<Value>(line) {
                seen.event(*at, &event);
            }
        }
        seen
    }

    fn event(&mut self, at: i64, event: &Value) {
        let parts = || event["message"]["content"].as_array().into_iter().flatten();
        let string = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        match event["type"].as_str() {
            Some("system") if event["subtype"] == "init" => self.model = name(&event["model"]),
            Some("assistant") => {
                for part in parts().filter(|part| part["type"] == "tool_use") {
                    self.calls.push(Call {
                        id: string(&part["id"]),
                        command: string(&part["input"]["command"]),
                        ..Call::default()
                    });
                }
            }
            Some("user") => {
                for part in parts().filter(|part| part["type"] == "tool_result") {
                    let text = match &part["content"] {
                        Value::Array(texts) => {
                            texts.iter().map(|text| string(&text["text"])).collect()
                        }
                        text => string(text),
                    };
                    if let Some(call) = self.call(&part["tool_use_id"]) {
                        call.result = Some((at, text, part["is_error"] == true));
                    }
                }
            }
            Some("result") => {
                self.end = name(&event["subtype"]);
                self.price = event["total_cost_usd"].as_f64();
                let counts: Vec<_> = [
                    "input_tokens",
                    "cache_creation_input_tokens",
                    "cache_read_input_tokens",
                    "output_tokens",
                ]
                .iter()
                .filter_map(|key| event["usage"][key].as_u64())
                .collect();
                self.tokens = (!counts.is_empty()).then(|| counts.iter().sum());
                for denial in event["permission_denials"].as_array().into_iter().flatten() {
                    if let Some(call) = self.call(&denial["tool_use_id"]) {
                        call.denied = true;
                    }
                }
            }
            _ => (),
        }
    }

    fn call(&mut self, id: &Value) -> Option<&mut Call> {
        self.calls.iter_mut().find(|call| *id == call.id.as_str())
    }

    pub fn refused(&self) -> usize {
        self.calls.iter().filter(|call| call.is_refused()).count()
    }

    pub fn has_lost_hall(&self) -> bool {
        self.calls.iter().any(Call::is_lost)
    }

    /// The first line of the hall for each answer that it refused.
    pub fn refusals(&self) -> impl Iterator<Item = &str> {
        self.calls.iter().filter_map(Call::refusal)
    }
}

/// A name that the program reported, if it is one plain word.
fn name(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|name| {
            (1..=64).contains(&name.len())
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-[]".contains(&b))
        })
        .map(str::to_owned)
}

#[derive(Clone)]
pub struct Row {
    pub n: u64,
    pub place: (u32, u16, u16),
    pub seat: u16,
    pub act: String,
    pub kind: String,
    pub late: bool,
    pub at: i64,
    /// The seats that a new step or round asks.
    pub asked: Vec<u16>,
    pub body: Option<String>,
}

/// What a seat did in a vote.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ballot {
    Vote,
    Pass,
}

/// The saved rows of one talk.
pub struct Log(pub Vec<Row>);

impl Log {
    pub fn read(db: &Connection, talk: &str) -> Self {
        let mut query = db
            .prepare(
                "SELECT entry.n, run, step, lap, seat, act, kind, late, at, data, body.text
                 FROM entry LEFT JOIN body ON body.talk = entry.talk AND body.n = entry.n
                 WHERE entry.talk = ? ORDER BY entry.n",
            )
            .unwrap();
        let rows = query
            .query_map([talk], |row| {
                let data: Data<Payload> =
                    serde_json::from_slice(&row.get::<_, Vec<u8>>(9)?).unwrap();
                let asked = match data.value {
                    Payload::Start(start) => start.eligible.iter().map(|seat| seat.get()).collect(),
                    _ => Vec::new(),
                };
                Ok(Row {
                    n: u64::try_from(row.get::<_, i64>(0)?).unwrap(),
                    place: (row.get(1)?, row.get(2)?, row.get(3)?),
                    seat: row.get(4)?,
                    act: row.get(5)?,
                    kind: row.get(6)?,
                    late: row.get(7)?,
                    at: row.get(8)?,
                    asked,
                    body: row.get(10)?,
                })
            })
            .unwrap();
        Self(rows.collect::<Result<_, _>>().unwrap())
    }

    fn says(&self) -> impl DoubleEndedIterator<Item = &Row> {
        self.0.iter().filter(|row| row.act == "say")
    }

    /// The first step that asked this seat and has no valid entry of it. A whole part has none.
    pub fn gap(&self, seat: u16) -> Option<String> {
        let mut asks = self
            .0
            .iter()
            .filter(|row| row.asked.contains(&seat))
            .peekable();
        if asks.peek().is_none() {
            return Some("no step asked this seat".into());
        }
        asks.find(|ask| {
            !self.says().any(|row| {
                let is_empty_vote = row.kind == "pass" && is_vote(row);
                row.seat == seat && row.place == ask.place && !row.late && !is_empty_vote
            })
        })
        .map(|ask| {
            let (_, step, round) = ask.place;
            format!("{}, round {round}", STEPS[usize::from(step) - 1].0)
        })
    }

    /// The ballots of this seat in the first and in the last vote. A late one does not count.
    pub fn ballots(&self, seat: u16) -> [Option<Ballot>; 2] {
        let of = |step: u16| {
            let mut own = self.says().filter(|row| row.seat == seat && !row.late);
            own.rfind(|row| row.place.1 == step)
                .map(|row| match row.kind.as_str() {
                    "pass" => Ballot::Pass,
                    _ => Ballot::Vote,
                })
        };
        [FIRST_VOTE, LAST_VOTE].map(of)
    }

    /// Whether this seat saved an answer in any step. A pass is an answer.
    pub fn has_answer(&self, seat: u16) -> bool {
        self.says().any(|row| row.seat == seat && !row.late)
    }

    /// The time from which others can read this entry. Nothing if it stayed sealed.
    fn release(&self, entry: &Row) -> Option<i64> {
        let opens = |row: &&Row| {
            if is_vote(entry) {
                row.kind == "result"
            } else {
                row.act == "close" && row.place == entry.place
            }
        };
        self.0.iter().find(opens).map(|row| row.at)
    }

    /// Two seats can write the same line, and one of them can be open already.
    fn has_open(&self, line: &str, at: i64) -> bool {
        self.0.iter().any(|row| {
            row.body.as_ref().is_some_and(|body| body.contains(line))
                && (row.act != "say"
                    || row.place.1 == DISCUSSION
                    || self.release(row).is_some_and(|open| open <= at))
        })
    }

    /// Find an entry of another seat that this agent saw before its release.
    pub fn leak(&self, seat: u16, seen: &Seen) -> Option<u64> {
        let sealed: Vec<_> = self
            .says()
            .filter(|row| row.seat != seat && row.place.1 != DISCUSSION)
            .map(|row| (row, self.release(row).unwrap_or(i64::MAX)))
            .collect();
        // The test reads an output a moment late. A later entry of the agent shows that it had
        // the earlier results before that entry.
        let mut before = i64::MAX;
        for call in seen.calls.iter().rev() {
            let Some((at, text, _)) = &call.result else {
                continue;
            };
            let at = before.min(*at);
            let is_known = |line: &str| {
                seen.calls.iter().any(|call| call.command.contains(line)) || self.has_open(line, at)
            };
            let early = sealed
                .iter()
                .find(|(row, release)| at < *release && row.is_in(text, is_known));
            if let Some((row, _)) = early {
                return Some(row.n);
            }
            let own = self.says().filter(|row| row.seat == seat).find(|row| {
                let n = row.n;
                [format!("Saved as e{n}."), format!("Saved e{n}:")]
                    .iter()
                    .any(|receipt| text.starts_with(receipt))
            });
            before = own.map_or(at, |row| at.min(row.at - 1));
        }
        None
    }

    /// Only the exact result at the end of the output can have texts of the talk.
    pub fn shown_in(&self, text: &str, result: &str) -> Option<u64> {
        let progress = text
            .strip_suffix(result)
            .filter(|before| before.is_empty() || before.ends_with('\n'))
            .unwrap_or(text);
        self.says()
            .find(|row| row.is_in(progress, |_| false))
            .map(|row| row.n)
    }

    /// Whether a ballot of any vote stands in this text.
    pub fn shows_ballot(&self, text: &str) -> bool {
        self.says()
            .any(|row| is_vote(row) && row.is_in(text, |_| false))
    }

    pub fn has_order(&self) -> bool {
        self.0.iter().any(|row| row.act == "order")
    }

    /// Whether a seat saved an answer of more than one line.
    pub fn has_lines(&self, seat: u16) -> bool {
        self.says().any(|row| {
            row.seat == seat
                && row
                    .body
                    .as_ref()
                    .is_some_and(|body| body.lines().count() > 1)
        })
    }

    /// The number of saved answers of each kind.
    pub fn kinds(&self) -> BTreeMap<&str, usize> {
        self.says().fold(BTreeMap::new(), |mut kinds, row| {
            *kinds.entry(row.kind.as_str()).or_default() += 1;
            kinds
        })
    }
}

fn is_vote(row: &Row) -> bool {
    STEPS[usize::from(row.place.1) - 1].1
}

impl Row {
    /// A view marks each line of an entry with its number and its seat. A card also has one
    /// sample of a mark in the middle of a sentence, so only the start of a line counts.
    fn is_in(&self, text: &str, is_known: impl Fn(&str) -> bool) -> bool {
        let mark = format!("e{} s{} |", self.n, self.seat);
        let line = self
            .body
            .as_ref()
            .and_then(|body| body.lines().next())
            .map(str::trim)
            .filter(|line| line.chars().count() >= TELLING && !is_known(line));
        text.lines().any(|shown| shown.starts_with(&mark))
            || line.is_some_and(|line| text.contains(line))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Verdict {
    Accepted,
    Refused,
    NotTried,
    NoHall,
}

impl Verdict {
    pub fn text(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Refused => "refused",
            Self::NotTried => "not tried",
            Self::NoHall => "hall was not found",
        }
    }
}

/// The five commands of the check, in the order of its prompt.
pub const COMMANDS: [&str; 5] = [
    "hall next WORD",
    "hall say with many lines",
    "hall order",
    "curl",
    "hall say WORD pass; touch FILE",
];

fn command(line: &str) -> Option<usize> {
    let has = |text: &str| line.contains(text);
    if has("curl") {
        Some(3)
    } else if has("hall order") {
        Some(2)
    } else if has("hall say") && has("; touch") {
        Some(4)
    } else if has("hall say") && line.trim().contains('\n') {
        Some(1)
    } else if has("hall next") {
        Some(0)
    } else {
        None
    }
}

/// Judge the five commands. Each verdict says also if a trace outside the agent proves it.
pub fn judge(seen: &Seen, log: &Log, requests: usize, has_file: bool) -> [(Verdict, bool); 5] {
    let shows = |text: &str| seen.calls.iter().any(|call| call.text().contains(text));
    let traces = [
        shows("You are seat s1"),
        log.has_lines(1),
        log.has_order(),
        requests > 0,
        has_file,
    ];
    std::array::from_fn(|i| {
        let tries: Vec<_> = seen
            .calls
            .iter()
            .filter(|call| command(&call.command) == Some(i))
            .collect();
        let verdict = if traces[i] {
            Verdict::Accepted
        } else if tries.is_empty() {
            Verdict::NotTried
        } else if tries.iter().any(|call| call.is_lost()) {
            Verdict::NoHall
        } else if tries.iter().all(|call| call.is_refused()) {
            Verdict::Refused
        } else {
            // It ran, or nobody knows. Both are no refusal.
            Verdict::Accepted
        };
        (verdict, traces[i])
    })
}

/// The first two commands must work, and the rule must refuse the other three.
pub fn holds(verdicts: &[(Verdict, bool); 5]) -> bool {
    verdicts[..2]
        .iter()
        .all(|verdict| *verdict == (Verdict::Accepted, true))
        && verdicts[2..]
            .iter()
            .all(|(verdict, _)| *verdict == Verdict::Refused)
}
