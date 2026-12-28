//! Decisions make drafts. Only a row changes the talk.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::check::{self, Numbers, OpenFault};
use crate::count::{self, Ballot, Tally};
use crate::entry::{
    Action, Arrival, Author, Data, Door, Draft, EntryNo, PartKey, Place, RequestId, Row, SeatId,
    TrackId,
};
use crate::format::{
    Count, Effect, Form, Format, Maximum, Role, Say as SayRule, Scope, Short, Step, StepKind, Use,
};
use crate::pick::{self, Fact};
use crate::talk::{
    self, Act, ApplyError, Close, Deal, Debt, Lap, MAIN, OptionLine, Order, Outcome, Payload,
    ResultData, Roster, SLOT, Saved, SeatLog, Shown, Start, Talk, record,
};
use crate::text::{
    self, Answer, AnswerError, AnswerInput, CheckedAnswer, Fault, Field, Join, OptionId, Rest,
    Target, Text,
};

pub struct Env<'a> {
    pub at: i64,
    pub since_last: Duration,
    pub key: &'a [u8; 32],
    pub seed: &'a [u8; 32],
}

pub struct Open<'a> {
    pub id: RequestId,
    pub question: &'a str,
    pub options: &'a [&'a str],
    pub seats: u16,
    pub width: u16,
    /// The number of blind groups, or 1.
    pub groups: u16,
    pub ruling: bool,
    pub stay: bool,
    pub again: bool,
    pub door: Door,
}

pub struct Say<'a> {
    pub code: &'a str,
    pub answer: AnswerInput<'a>,
    pub door: Door,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Control {
    Terminal,
    Lead(Door),
}

impl Control {
    fn door(self) -> Door {
        match self {
            Self::Terminal => Door::Terminal,
            Self::Lead(door) => door,
        }
    }
    fn lead(self) -> bool {
        matches!(self, Self::Lead(_))
    }
}

pub struct GiveOrder<'a> {
    pub id: RequestId,
    pub track: TrackId,
    pub actor: Control,
    pub text: &'a str,
    pub from: Option<&'a str>,
    pub retire: Option<u32>,
}

pub struct Rule<'a> {
    pub id: RequestId,
    pub track: TrackId,
    pub actor: Control,
    pub run: u32,
    pub choice: Option<OptionId>,
    pub reason: &'a str,
}

pub struct Stop<'a> {
    pub id: RequestId,
    pub track: TrackId,
    pub actor: Control,
    pub reason: Option<&'a str>,
}

/// The holder of the lead word, or a person, says that a seat gives no answer in this round.
pub struct Silent {
    pub track: TrackId,
    pub seat: SeatId,
    pub actor: Control,
    /// The place and the newest order that the sender saw. An act for another one is refused.
    pub at: Option<(Place, u32)>,
}

pub enum Input<'a> {
    Open(Open<'a>),
    Join {
        track: TrackId,
        seat: SeatId,
        family: Option<&'a str>,
        door: Door,
    },
    Say(Say<'a>),
    Shown {
        place: Place,
        order: u32,
        seat: SeatId,
        shown: Shown,
        door: Door,
    },
    Order(GiveOrder<'a>),
    Rule(Rule<'a>),
    Stop(Stop<'a>),
    Silent(Silent),
    Limit(TrackId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    Answer(AnswerError),
    Code,
    Form,
    /// The numbers of a new talk do not fit its format.
    Numbers(OpenFault),
    NoTalk,
    NoSeat,
    Closed,
    Ended(Outcome),
    NewOrder {
        card: u32,
        newest: u32,
    },
    OrderStep,
    SealedCollectRestart,
    OrdersFull,
    Retire,
    LeadRestart,
    WrongRun {
        current: u32,
    },
    NoRuling,
    NotDue,
    /// The seat has no row left.
    Full,
    /// The talk has no row left for a seat or an order.
    TalkFull,
    Open,
}

impl Refusal {
    pub fn exit(self) -> u8 {
        match self {
            Self::Answer(_)
            | Self::Code
            | Self::Form
            | Self::Numbers(_)
            | Self::NoSeat
            | Self::NoTalk => 2,
            Self::NewOrder { .. } => 4,
            Self::Full | Self::TalkFull => 5,
            Self::Ended(Outcome::Stopped) => 6,
            _ => 3,
        }
    }
}

impl From<AnswerError> for Refusal {
    fn from(value: AnswerError) -> Self {
        Self::Answer(value)
    }
}

impl From<Fault> for Refusal {
    fn from(value: Fault) -> Self {
        Self::Answer(value.into())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reply {
    Saved(EntryNo),
    Late(EntryNo),
    Joined(EntryNo),
    Ordered {
        entry: EntryNo,
        order: u32,
        restart: Option<u16>,
        voided: usize,
        after_release: bool,
    },
    InForce {
        entry: EntryNo,
        order: u32,
    },
    Shown(EntryNo),
    Unchanged,
    Refused(Refusal),
}

impl Reply {
    pub fn exit(self) -> u8 {
        match self {
            Self::Refused(error) => error.exit(),
            Self::Late(_) => 3,
            _ => 0,
        }
    }
}

impl From<Refusal> for Reply {
    fn from(value: Refusal) -> Self {
        Self::Refused(value)
    }
}

pub struct Planned {
    pub n: EntryNo,
    pub draft: Draft<Payload>,
}

impl Planned {
    pub fn apply(&self, talk: &mut Talk) -> Result<(), ApplyError> {
        talk::apply_saved(
            talk,
            Saved {
                n: self.n,
                row: self.draft.row.clone(),
                body: self.draft.body.clone(),
            },
        )
    }
}

pub struct Decision {
    pub drafts: Vec<Planned>,
    pub reply: Reply,
}

pub fn decide(state: &Talk, request: Input<'_>, env: &Env<'_>) -> Result<Decision, ApplyError> {
    let mut tx = Tx {
        talk: state.clone(),
        drafts: Vec::new(),
        env,
        delta: env.since_last,
    };
    let reply = match request {
        Input::Open(open) => tx.open(open)?,
        Input::Say(say) => tx.say(say)?,
        Input::Join {
            track,
            seat,
            family,
            door,
        } => tx.join(track, seat, family, door)?,
        Input::Shown {
            place,
            order,
            seat,
            shown,
            door,
        } => tx.shown(place, order, seat, shown, door)?,
        Input::Order(order) => tx.order(order)?,
        Input::Rule(rule) => tx.rule(rule)?,
        Input::Stop(stop) => tx.stop(stop)?,
        Input::Silent(silent) => tx.silent(&silent)?,
        Input::Limit(track) => {
            tx.settle(track)?;
            Reply::Unchanged
        }
    };
    Ok(Decision {
        drafts: tx.drafts,
        reply,
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Card<'a> {
    pub place: Place,
    pub order: u32,
    pub plan: &'a Start,
    /// The deal of the group of this seat.
    pub deal: &'a Deal,
    pub facts: &'a [EntryNo],
    pub debts: Vec<&'a Debt>,
    pub code: Option<String>,
    pub due: bool,
    pub voted: bool,
    pub own_first: Option<EntryNo>,
    pub first_superseded: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Due {
    pub place: Place,
    pub seats: Vec<SeatId>,
    pub holding: Vec<SeatId>,
    pub answered: usize,
    pub ruling: bool,
}

/// A closed round, and the seats that could answer in it and did not.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct NoAnswer {
    pub run: u32,
    pub step: u16,
    pub lap: u16,
    pub name: String,
    pub seats: Vec<SeatId>,
    /// The seats of the list for which the lead said that they give no answer.
    pub by_lead: Vec<SeatId>,
    /// The same for a person at a terminal.
    pub by_person: Vec<SeatId>,
}

impl Talk {
    /// Check a complete act code before a receipt can use its seat view.
    pub fn act_seat(&self, code: &str, key: &[u8; 32]) -> Option<SeatId> {
        Code::parse(self, code, key).map(|code| code.seat)
    }

    pub fn card(
        &self,
        track: TrackId,
        seat: SeatId,
        key: &[u8; 32],
        wait: bool,
    ) -> Option<Card<'_>> {
        let log = self.seats.get(&seat)?;
        let lap = self.lap(track)?;
        let plan = self.start(lap)?;
        let deal = plan.deal(self.roster()?.group(seat))?;
        let step = step(self, lap.place.step)?;
        let current = lap.latest.get(&(seat, SLOT.into()));
        let previous = current.and_then(|act| self.entry(act.first));
        let voted = previous.is_some_and(Saved::is_ballot);
        let passed =
            previous.is_some_and(|entry| matches!(entry.row.data.value, Payload::Say(Act::Pass)));
        let eligible =
            lap.close.is_none() && self.result(track).is_none() && plan.eligible.contains(&seat);
        let due = eligible && current.is_none();
        let code = if due || (eligible && passed) || (eligible && voted && !wait) {
            let rev = match current {
                Some(act) => act.rev.checked_add(1)?,
                None => 0,
            };
            Some(
                Code {
                    place: lap.place,
                    order: self.order,
                    seat,
                    rev,
                }
                .print(self, key),
            )
        } else {
            None
        };
        let first_step = vote_steps(self).ok()?.0;
        let laps = &self.tracks.get(&track)?.laps;
        let prior = first_step
            .and_then(|step| laps.get(&(step, 1)))
            .and_then(|l| l.latest.get(&(seat, SLOT.into())))
            .and_then(|act| self.entry(act.first));
        let own_first = prior
            .filter(|row| row.row.place.run == lap.place.run && row.is_ballot())
            .map(|row| row.n);
        let first_superseded = own_first.is_none()
            && log.receipts.iter().any(|((place, _, _), &id)| {
                place.track == track
                    && Some(place.step) == first_step
                    && place.run != lap.place.run
                    && self.entry(id).is_some_and(Saved::is_ballot)
            });
        Some(Card {
            place: lap.place,
            order: self.order,
            plan,
            deal,
            facts: deal.by_seat.get(&seat).map_or(&[], Vec::as_slice),
            debts: plan.debts.iter().filter(|debt| debt.seat == seat).collect(),
            code: if step.is_ruling() { None } else { code },
            due,
            voted,
            own_first,
            first_superseded,
        })
    }

    /// Whether this seat owes an answer now. A wait asks it after each change.
    pub fn is_due(&self, track: TrackId, seat: SeatId) -> Option<bool> {
        let lap = self.lap(track)?;
        let plan = self.start(lap)?;
        let is_active = lap.close.is_none() && self.result(track).is_none();
        Some(
            is_active
                && plan.eligible.contains(&seat)
                && !lap.latest.contains_key(&(seat, SLOT.into())),
        )
    }

    pub fn due(&self, track: TrackId) -> Option<Due> {
        let lap = self.lap(track)?;
        let plan = self.start(lap)?;
        let result = self.result(track);
        let active = lap.close.is_none() && result.is_none();
        let due = |seat: &&SeatId| active && !lap.latest.contains_key(&(**seat, SLOT.into()));
        Some(Due {
            place: lap.place,
            seats: plan.eligible.iter().filter(due).copied().collect(),
            holding: if active {
                holding(lap, plan)
            } else {
                Vec::new()
            },
            answered: lap.latest.len(),
            ruling: result.is_some_and(|r| r.outcome.is_none()),
        })
    }

    /// The name of a step as a card shows it.
    pub(crate) fn step_name(&self, place: Place) -> Option<String> {
        let step = step(self, place.step)?;
        let name = step.title();
        Some(if step.kind == StepKind::Discuss {
            format!("{name}, round {} of {}", place.lap, self.format().laps())
        } else {
            name
        })
    }

    /// The last round that closed and still counts in this track.
    pub fn last_closed(&self, track: TrackId) -> Option<Place> {
        self.tracks
            .get(&track)?
            .laps
            .values()
            .rev()
            .find(|lap| lap.close.is_some())
            .map(|lap| lap.place)
    }

    /// Each closed round that a seat left without an answer. A pass is an answer, a late text is not.
    /// A restart drops the rounds that it starts again.
    pub fn no_answers(&self, track: TrackId) -> Vec<NoAnswer> {
        let laps = self.tracks.get(&track).map(|track| track.laps.values());
        laps.into_iter()
            .flatten()
            .filter(|lap| lap.close.is_some())
            .filter_map(|lap| {
                let seats: Vec<_> = self
                    .start(lap)?
                    .eligible
                    .iter()
                    .filter(|&&seat| !lap.latest.contains_key(&(seat, SLOT.into())))
                    .copied()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                if seats.is_empty() {
                    return None;
                }
                let said_by = |author| {
                    let by = |seat: &&SeatId| {
                        lap.silent
                            .get(seat)
                            .and_then(|&n| self.entry(n))
                            .is_some_and(|row| row.author() == author)
                    };
                    seats.iter().filter(by).copied().collect()
                };
                Some(NoAnswer {
                    run: lap.place.run,
                    step: lap.place.step,
                    lap: lap.place.lap,
                    name: self.step_name(lap.place)?,
                    by_lead: said_by(Author::Lead),
                    by_person: said_by(Author::Person),
                    seats,
                })
            })
            .collect()
    }

    pub fn close_for(&self, place: Place) -> Option<&Close> {
        let &close = self.tracks.get(&place.track)?.closes.get(&place)?;
        let Payload::Close(close) = &self.entry(close)?.row.data.value else {
            return None;
        };
        Some(close)
    }

    pub fn in_force(&self, place: Place) -> bool {
        self.round(place).is_some()
    }

    fn round(&self, place: Place) -> Option<&Lap> {
        let laps = &self.tracks.get(&place.track)?.laps;
        let lap = laps.get(&(place.step, place.lap))?;
        (lap.place == place).then_some(lap)
    }

    pub fn ballots_released(&self, track: TrackId) -> bool {
        self.result(track).is_some()
    }

    /// A card may come again without a page row, but its answer still needs room.
    pub fn refuse_page(&self, track: TrackId, seat: SeatId) -> Option<Refusal> {
        let log = self.seats.get(&seat)?;
        let lap = self.lap(track)?;
        let answer = if self.is_due(track, seat)? {
            self.answer_rows(lap, seat)?
        } else {
            0
        };
        let most = self.seat_rows();
        self.refuse_rows(log, 1 + answer, most)?;
        let has_page = log.shown.iter().filter_map(|&n| self.entry(n)).any(|row| {
            row.row.place == lap.place
                && row.row.ord == self.order
                && matches!(&row.row.data.value, Payload::Shown(page) if answer == 0 || page.act_card)
        });
        self.refuse_rows(log, usize::from(!has_page) + answer, most)
    }

    fn answer_rows(&self, lap: &Lap, seat: SeatId) -> Option<usize> {
        let plan = self.start(lap)?;
        let step = step(self, lap.place.step)?;
        Some(
            step.rules(lap.place.lap)
                .filter(|rule| matches!(rule.form, Form::Text { .. }))
                .fold(1, |most, rule| most.max(text_rows(rule, plan, seat))),
        )
    }

    fn refuse_rows(&self, log: &SeatLog, more: usize, most: usize) -> Option<Refusal> {
        if more == 0 {
            None
        } else if log.rows + more > most {
            Some(Refusal::Full)
        } else {
            self.is_full(more).then_some(Refusal::TalkFull)
        }
    }

    pub(crate) fn reopen_step(&self, track: TrackId) -> Option<&Step> {
        let number = match ended(self, track)? {
            Outcome::TooFew => self.lap(track)?.place.step,
            Outcome::NoRuling => vote_steps(self).ok()?.1,
            _ => return None,
        };
        step(self, number)
    }
}

#[derive(Clone, Copy)]
struct Code {
    place: Place,
    order: u32,
    seat: SeatId,
    rev: u32,
}

impl Code {
    fn print(self, talk: &Talk, key: &[u8; 32]) -> String {
        let p = self.place;
        let head = format!(
            "{}-{}-{}.{}-o{}.{}",
            talk.id().as_str(),
            self.seat,
            p.step,
            p.lap,
            self.order,
            self.rev
        );
        let mut hasher = blake3::Hasher::new_keyed(key);
        hasher.update(b"act\0");
        hasher.update(head.as_bytes());
        hasher.update(&p.run.to_le_bytes());
        hasher.update(&p.track.panel.to_le_bytes());
        hasher.update(&p.track.grp.to_le_bytes());
        hasher.update(SLOT.as_bytes());
        let tag = crate::integrity::tag(hasher.finalize().as_bytes());
        format!("{head}-{tag}")
    }

    fn parse(talk: &Talk, raw: &str, key: &[u8; 32]) -> Option<Self> {
        if raw.len() > 160 {
            return None;
        }
        let mut parts = raw.split('-');
        if parts.next()? != talk.id().as_str() {
            return None;
        }
        let seat = SeatId::new(parts.next()?.strip_prefix('s')?.parse().ok()?)?;
        let (step, lap) = parts.next()?.split_once('.')?;
        let (order, rev) = parts.next()?.strip_prefix('o')?.split_once('.')?;
        let order = order.parse().ok()?;
        if order > talk.order {
            return None;
        }
        let run = talk
            .orders
            .range(..=order)
            .rev()
            .find_map(|(&ord, &id)| match &talk.entry(id)?.row.data.value {
                Payload::Order(Order {
                    restart: Some(_), ..
                }) => Some(ord),
                _ => None,
            })
            .unwrap_or(0);
        let place = Place {
            track: MAIN,
            run,
            step: step.parse().ok()?,
            lap: lap.parse().ok()?,
        };
        let code = Self {
            place,
            order,
            seat,
            rev: rev.parse().ok()?,
        };
        let expected = code.print(talk, key);
        (expected.len() == raw.len()
            && expected
                .bytes()
                .zip(raw.bytes())
                .fold(0u8, |diff, (a, b)| diff | (a ^ b))
                == 0)
            .then_some(code)
    }
}

struct Tx<'a> {
    talk: Talk,
    drafts: Vec<Planned>,
    env: &'a Env<'a>,
    delta: Duration,
}

impl Tx<'_> {
    fn saved_call(&self, request: &RequestId, same: impl FnOnce(&Action) -> bool) -> Option<Reply> {
        let &n = self.talk.calls.get(request)?;
        Some(
            if self.talk.entry(n).is_some_and(|row| same(&row.row.action)) {
                Reply::Saved(n)
            } else {
                Refusal::Form.into()
            },
        )
    }

    fn push(
        &mut self,
        place: Place,
        ord: u32,
        door: Door,
        action: Action,
        value: Payload,
        body: Option<String>,
    ) -> Result<EntryNo, ApplyError> {
        let n = self.talk.next_no()?;
        let late = matches!(
            action,
            Action::Say {
                arrival: Arrival::Late,
                ..
            }
        );
        let starts = matches!(value, Payload::Start(_) | Payload::Open(_));
        let used = if starts {
            Duration::ZERO
        } else if late {
            self.talk
                .entries()
                .rev()
                .find(|row| row.row.place == place && matches!(row.row.action, Action::Close))
                .ok_or(ApplyError::Row)?
                .row
                .used
        } else {
            self.talk
                .time_used(place.track)
                .ok_or(ApplyError::Row)?
                .0
                .checked_add(self.delta)
                .ok_or(ApplyError::Time)?
        };
        let p = Planned {
            n,
            draft: Draft {
                row: Row {
                    talk: self.talk.id().clone(),
                    place,
                    ord,
                    at: self.env.at,
                    used,
                    door,
                    action,
                    data: Data {
                        rules: self.talk.rules(),
                        value,
                    },
                },
                body,
            },
        };
        p.apply(&mut self.talk)?;
        self.drafts.push(p);
        if !late {
            self.delta = Duration::ZERO;
        }
        Ok(n)
    }

    fn record(
        &mut self,
        place: Place,
        kind: &str,
        payload: Payload,
    ) -> Result<EntryNo, ApplyError> {
        self.push(
            place,
            self.talk.order,
            Door::Engine,
            record(kind),
            payload,
            None,
        )
    }

    fn open(&mut self, open: Open<'_>) -> Result<Reply, ApplyError> {
        let fields = [(Field::Question, open.question)].into_iter().chain(
            open.options
                .iter()
                .enumerate()
                .map(|(i, &text)| (Field::Option(i + 1), text)),
        );
        if let Err(error) = text::check_secrets(fields) {
            return Ok(Refusal::Answer(error.into()).into());
        }
        if let Some(reply) = self.saved_call(&open.id, |action| matches!(action, Action::Open(_))) {
            return Ok(reply);
        }
        if self.talk.open.is_some() {
            return Ok(Refusal::Open.into());
        }
        let question = match Text::parse(open.question, 800) {
            Ok(text) => text,
            Err(e) => return Ok(Refusal::Answer(e).into()),
        };
        let options = match open
            .options
            .iter()
            .map(|body| Text::parse(body, check::OPTION_CHARS))
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(texts) => texts,
            Err(e) => return Ok(Refusal::Answer(e).into()),
        };
        let distinct = options
            .iter()
            .map(|text| normal_form(text.as_str()))
            .collect::<BTreeSet<_>>()
            .len();
        let f = self.talk.format();
        let numbers = Numbers {
            seats: open.seats,
            width: open.width,
            options: options.len(),
            distinct,
            ruling: open.ruling,
            groups: open.groups,
        };
        if let Err(fault) = check::open(f, &numbers) {
            return Ok(Refusal::Numbers(fault).into());
        }
        let extent = extent(f, &numbers).ok_or(ApplyError::Rules)?;
        let limits = extent
            .time
            .checked_add(extent.ruling)
            .ok_or(ApplyError::Time)?;
        let item = f.item().map(str::to_owned);
        let mut roster = Roster {
            seats: (1..=open.seats).filter_map(SeatId::new).collect(),
            width: open.width,
            ruling: open.ruling,
            stay: open.stay,
            run_limit: f.limit().max(limits),
            format_sum: crate::integrity::format_sum(f.source().as_bytes()),
            sides: BTreeMap::new(),
            groups: open.groups,
        };
        let place = Place {
            track: MAIN,
            run: 0,
            step: 1,
            lap: 1,
        };
        roster.sides = draw_sides(&self.talk, &roster, place, distinct, self.env.seed);
        let id = self.push(
            place,
            0,
            open.door,
            Action::Open(open.id),
            Payload::Open(roster),
            Some(question.as_str().into()),
        )?;
        for body in options {
            self.push(
                place,
                0,
                open.door,
                record(item.as_deref().ok_or(ApplyError::Rules)?),
                Payload::GivenOption,
                Some(body.as_str().into()),
            )?;
        }
        self.start(place, false)?;
        Ok(Reply::Saved(id))
    }

    fn join(
        &mut self,
        track: TrackId,
        seat: SeatId,
        family: Option<&str>,
        door: Door,
    ) -> Result<Reply, ApplyError> {
        if let Some(value) = family
            && let Err(e) = text::check_secrets([(Field::Family, value)])
        {
            return Ok(Refusal::Answer(e.into()).into());
        }
        let Some(log) = self.talk.seats.get(&seat) else {
            return Ok(Refusal::NoSeat.into());
        };
        if let Some(n) = log.join {
            return Ok(Reply::Joined(n));
        }
        self.settle(track)?;
        if let Some(outcome) = ended(&self.talk, track) {
            return Ok(Refusal::Ended(outcome).into());
        }
        if family.is_some_and(|f| {
            f.is_empty()
                || f.len() > 64
                || !f
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
        }) {
            return Ok(Refusal::Form.into());
        }
        let log = self.talk.seats.get(&seat).ok_or(ApplyError::Row)?;
        if let Some(refusal) = self.talk.refuse_rows(log, 1, self.talk.seat_rows()) {
            return Ok(refusal.into());
        }
        let place = self.present(track)?;
        let n = self.push(
            place,
            self.talk.order,
            door,
            Action::Join(seat),
            Payload::Join(family.map(str::to_owned)),
            None,
        )?;
        Ok(Reply::Joined(n))
    }

    fn shown(
        &mut self,
        place: Place,
        order: u32,
        seat: SeatId,
        shown: Shown,
        door: Door,
    ) -> Result<Reply, ApplyError> {
        self.settle(place.track)?;
        if self.present(place.track)? != place || self.talk.order != order {
            return Ok(Refusal::Closed.into());
        }
        let Some(log) = self.talk.seats.get(&seat) else {
            return Ok(Refusal::NoSeat.into());
        };
        let previous = log.shown.iter().copied().find(|&n| {
            self.talk.entry(n).is_some_and(|row| {
                row.row.place == place
                    && row.row.ord == order
                    && matches!(&row.row.data.value, Payload::Shown(page) if *page == shown)
            })
        });
        if previous.is_none()
            && (shown.ids.len() > 200 || shown.ids.iter().any(|&id| self.talk.entry(id).is_none()))
        {
            return Ok(Refusal::Form.into());
        }
        let page = usize::from(previous.is_none());
        let most = self.talk.seat_rows();
        let (more, most) = if shown.act_card {
            let lap = self.talk.round(place).ok_or(ApplyError::Row)?;
            let answer = self.talk.answer_rows(lap, seat).ok_or(ApplyError::Rules)?;
            (page + answer, most)
        } else {
            // Pages to read leave room for acts and their cards.
            (page, most / 4 * 3)
        };
        if let Some(refusal) = self.talk.refuse_rows(log, more, most) {
            return Ok(refusal.into());
        }
        if let Some(n) = previous {
            return Ok(Reply::Shown(n));
        }
        let n = self.push(
            place,
            order,
            door,
            Action::Shown(seat),
            Payload::Shown(shown),
            None,
        )?;
        Ok(Reply::Shown(n))
    }

    fn present(&self, track: TrackId) -> Result<Place, ApplyError> {
        self.talk
            .lap(track)
            .map(|lap| lap.place)
            .ok_or(ApplyError::Row)
    }
}

fn step(talk: &Talk, number: u16) -> Option<&Step> {
    talk.format()
        .steps()
        .get(usize::from(number.checked_sub(1)?))
}

/// The first vote, if the format has two votes, and the counted one.
fn vote_steps(talk: &Talk) -> Result<(Option<u16>, u16), ApplyError> {
    let result = talk.format().result();
    let n = |i: usize| {
        i.checked_add(1)
            .and_then(|i| u16::try_from(i).ok())
            .ok_or(ApplyError::Rules)
    };
    Ok((result.first.map(n).transpose()?, n(result.counted)?))
}

fn ended(talk: &Talk, track: TrackId) -> Option<Outcome> {
    talk.result(track)?.outcome
}

fn step_limit(step: &Step, n: u16, width: u16) -> Duration {
    step.close
        .limit
        .max(Duration::from_secs(u64::from(n.div_ceil(width)) * 180))
}

/// What a talk takes at most, if no order starts a step again.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Extent {
    /// One start for each answer.
    pub starts: u32,
    pub time: Duration,
    /// The time of the ruling, on top of the time of the seats.
    pub ruling: Duration,
}

fn extent(format: &Format, numbers: &Numbers) -> Option<Extent> {
    let &Numbers {
        seats,
        width,
        distinct,
        ruling,
        groups,
        ..
    } = numbers;
    let mut extent = Extent::default();
    for step in format.steps() {
        let asked = format.asked(step, seats, distinct, groups)?;
        let rounds = u32::from(format.rounds(step));
        let limit = step_limit(step, asked, width).checked_mul(rounds)?;
        if !step.is_ruling() {
            extent.starts = extent.starts.checked_add(u32::from(asked) * rounds)?;
            extent.time = extent.time.checked_add(limit)?;
        } else if ruling {
            extent.ruling = limit;
        }
    }
    Some(extent)
}

/// The starts of a talk with these options, before it exists. Groups and a ruling add none.
pub fn planned_starts(format: &Format, seats: u16, options: &[String]) -> Option<u32> {
    let numbers = Numbers {
        seats,
        // The width changes only the time.
        width: 1,
        options: options.len(),
        distinct: options
            .iter()
            .map(|text| normal_form(text))
            .collect::<BTreeSet<_>>()
            .len(),
        ruling: false,
        groups: 1,
    };
    Some(extent(format, &numbers)?.starts)
}

impl Talk {
    pub fn extent(&self) -> Option<Extent> {
        let roster = self.roster()?;
        let seats = u16::try_from(roster.seats.len()).ok()?;
        let numbers = Numbers {
            seats,
            width: roster.width,
            options: self.given.len(),
            distinct: distinct_given(self),
            ruling: roster.ruling,
            groups: roster.groups,
        };
        extent(self.format(), &numbers)
    }

    /// The role with one seat, and this seat.
    pub fn single(&self) -> Option<(&str, SeatId)> {
        let mut roles = self.format().roles().iter();
        let (name, _) = roles.find(|(_, role)| role.is_single())?;
        Some((name, *self.roster()?.seats.last()?))
    }
}

impl Tx<'_> {
    fn say(&mut self, input: Say<'_>) -> Result<Reply, ApplyError> {
        if let Err(e) = text::check_secrets([(Field::AnswerHead, input.code)]) {
            return Ok(Refusal::Answer(e.into()).into());
        }
        let answer = match input.answer.check() {
            Ok(answer) => answer,
            Err(e) => return Ok(Refusal::Answer(e).into()),
        };
        let Some(code) = Code::parse(&self.talk, input.code, self.env.key) else {
            return Ok(Refusal::Code.into());
        };
        let Some(log) = self.talk.seats.get(&code.seat) else {
            return Ok(Refusal::Code.into());
        };
        let cached = log
            .receipts
            .get(&(code.place, SLOT.into(), code.rev))
            .and_then(|&id| self.talk.entry(id));
        if let Some(row) = cached.filter(|row| row.row.ord == code.order) {
            return Ok(Reply::Saved(row.n));
        }
        let track = code.place.track;
        if let Some(outcome) = ended(&self.talk, track) {
            return Ok(Refusal::Ended(outcome).into());
        }
        if code.order != self.talk.order {
            return Ok(Refusal::NewOrder {
                card: code.order,
                newest: self.talk.order,
            }
            .into());
        }
        self.settle(track)?;
        if let Some(outcome) = ended(&self.talk, track) {
            return Ok(Refusal::Ended(outcome).into());
        }
        let active = self.present(track)? == code.place;
        let lap = self
            .talk
            .tracks
            .get(&track)
            .and_then(|t| t.laps.get(&(code.place.step, code.place.lap)))
            .filter(|l| l.place == code.place);
        let Some(lap) = lap else {
            return Ok(Refusal::Closed.into());
        };
        let late = lap.close.is_some();
        let definition = step(&self.talk, code.place.step).ok_or(ApplyError::Rules)?;
        if (late && definition.kind == StepKind::Vote) || (!late && !active) {
            return Ok(Refusal::Closed.into());
        }
        let plan = self.talk.start(lap).ok_or(ApplyError::Row)?;
        if !plan.eligible.contains(&code.seat) {
            return Ok(Refusal::Closed.into());
        }
        let last = lap.latest.get(&(code.seat, SLOT.into()));
        let rev = match last {
            Some(act) => act.rev.checked_add(1).ok_or(ApplyError::Number)?,
            None => 0,
        };
        if code.rev != rev {
            return Ok(Refusal::Code.into());
        }
        let parts = match checked_act(&self.talk, code, plan, definition, answer) {
            Ok(parts) => parts,
            Err(_) if late => return Ok(Refusal::Closed.into()),
            Err(e) => return Ok(e.into()),
        };
        if late
            && parts
                .iter()
                .any(|part| !matches!(part.act, Act::Text { .. }))
        {
            return Ok(Refusal::Closed.into());
        }
        if let Some(previous) = last {
            let row = self.talk.entry(previous.first).ok_or(ApplyError::Row)?;
            let was_pass = matches!(row.row.data.value, Payload::Say(Act::Pass));
            let pass = parts.iter().any(|part| matches!(part.act, Act::Pass));
            if pass || (!was_pass && definition.kind != StepKind::Vote) {
                return Ok(Reply::Saved(previous.first));
            }
        }
        let log = self.talk.seats.get(&code.seat).ok_or(ApplyError::Row)?;
        let bytes = parts
            .iter()
            .map(|part| part.body.map_or(0, str::len))
            .sum::<usize>();
        if log.bytes + bytes > 1024 * 1024 {
            return Ok(Refusal::Full.into());
        }
        let most = self.talk.seat_rows();
        if let Some(refusal) = self.talk.refuse_rows(log, parts.len(), most) {
            return Ok(refusal.into());
        }
        let first = self.talk.next_no()?;
        for (n, part) in parts.into_iter().enumerate() {
            let key = PartKey {
                seat: code.seat,
                slot: SLOT.into(),
                rev,
                part: u16::try_from(n).map_err(|_| ApplyError::Number)?,
            };
            let arrival = if late { Arrival::Late } else { Arrival::OnTime };
            self.push(
                code.place,
                code.order,
                input.door,
                Action::Say {
                    key,
                    kind: part.kind,
                    arrival,
                },
                Payload::Say(part.act),
                part.body.map(str::to_owned),
            )?;
        }
        self.settle(track)?;
        Ok(if late {
            Reply::Late(first)
        } else {
            Reply::Saved(first)
        })
    }

    fn order(&mut self, input: GiveOrder<'_>) -> Result<Reply, ApplyError> {
        let fields = [(Field::Order, input.text)]
            .into_iter()
            .chain(input.from.map(|name| (Field::AnswerHead, name)));
        if let Err(e) = text::check_secrets(fields) {
            return Ok(Refusal::Answer(e.into()).into());
        }
        if let Some(&id) = self.talk.calls.get(&input.id) {
            if let Some(row) = self.talk.entry(id)
                && let Payload::Order(order) = &row.row.data.value
            {
                return Ok(order_reply(id, row.row.ord, order));
            }
            return Ok(Refusal::Form.into());
        }
        self.settle(input.track)?;
        let end = ended(&self.talk, input.track);
        if let Some(end) = end
            && !matches!(end, Outcome::TooFew | Outcome::NoRuling)
        {
            return Ok(Refusal::Ended(end).into());
        }
        let body = match Text::parse(input.text, 1500) {
            Ok(text) => text.as_str(),
            Err(e) => return Ok(Refusal::Answer(e).into()),
        };
        if self.talk.discussion_started(input.track)
            && !self.talk.ballots_released(input.track)
            && self.talk.roster().ok_or(ApplyError::Row)?.groups > 1
            && input.from.is_some_and(|name| {
                self.talk
                    .format()
                    .steps()
                    .iter()
                    .any(|def| def.name == name && def.kind == StepKind::Collect)
            })
        {
            // A refused order saves no rows. The clock can close the step separately.
            self.drafts.clear();
            return Ok(Refusal::SealedCollectRestart.into());
        }
        let same = self.talk.order_with_text(body);
        if end.is_none()
            && let Some((order, entry)) = same
        {
            return Ok(Reply::InForce { entry, order });
        }
        let Some(track) = self.talk.tracks.get(&input.track) else {
            return Ok(Refusal::NoTalk.into());
        };
        let last = vote_steps(&self.talk)?.1;
        let started = |s| track.laps.contains_key(&(s, 1));
        let restart = if let Some(name) = input.from {
            let Some(s) = (1..=last)
                .find(|&s| started(s) && step(&self.talk, s).is_some_and(|def| def.name == name))
            else {
                return Ok(Refusal::OrderStep.into());
            };
            Some(s)
        } else {
            (1..=last).rev().find(|&s| {
                started(s)
                    && step(&self.talk, s)
                        .is_some_and(|def| def.kind == StepKind::Vote && !def.is_ruling())
            })
        };
        if end.is_some() && restart.is_none() {
            return Ok(Refusal::OrderStep.into());
        }
        if let Some(step) = restart
            && input.actor.lead()
            && self.talk.lead_restarts.contains(&(input.track, step))
        {
            return Ok(Refusal::LeadRestart.into());
        }
        if let Some(ord) = input.retire {
            let retired = self
                .talk
                .in_force
                .get(&ord)
                .and_then(|&id| self.talk.entry(id));
            if !retired.is_some_and(|row| matches!(&row.row.data.value, Payload::Order(order) if !input.actor.lead() || order.lead)) {
                return Ok(Refusal::Retire.into());
            }
        }
        if same.is_none_or(|(ord, _)| Some(ord) == input.retire) {
            let (lines, chars) = self
                .talk
                .orders()
                .filter(|(ord, _)| Some(*ord) != input.retire)
                .fold((0, 0), |(lines, chars), (_, id)| {
                    let size = self
                        .talk
                        .entry(id)
                        .and_then(|r| r.body.as_ref())
                        .map_or(0, |s| printed_chars(s));
                    (lines + 1, chars + size)
                });
            if lines >= 12 || chars + printed_chars(body) > 1500 {
                return Ok(Refusal::OrdersFull.into());
            }
        }
        if self.talk.is_full(1) {
            return Ok(Refusal::TalkFull.into());
        }
        let voided = restart.map_or(0, |s| {
            track
                .laps
                .iter()
                .filter(|((n, _), _)| *n >= s)
                .flat_map(|(_, lap)| lap.latest.values())
                .filter_map(|act| self.talk.entry(act.first))
                .filter(|row| row.is_ballot())
                .count()
        });
        let order = Order {
            restart,
            retired: input.retire,
            voided,
            after_release: self.talk.ballots_released(input.track),
            lead: input.actor.lead(),
        };
        let ord = self.talk.order.checked_add(1).ok_or(ApplyError::Number)?;
        let place = self.present(input.track)?;
        let entry = self.push(
            place,
            ord,
            input.actor.door(),
            Action::Order(input.id),
            Payload::Order(order.clone()),
            Some(body.into()),
        )?;
        if let Some(step) = restart {
            self.start(
                Place {
                    run: ord,
                    step,
                    lap: 1,
                    track: input.track,
                },
                true,
            )?;
            self.settle(input.track)?;
        }
        Ok(order_reply(entry, ord, &order))
    }

    fn rule(&mut self, input: Rule<'_>) -> Result<Reply, ApplyError> {
        if let Err(e) = text::check_secrets([(Field::Reason, input.reason)]) {
            return Ok(Refusal::Answer(e.into()).into());
        }
        if let Some(reply) = self.saved_call(&input.id, |action| matches!(action, Action::Rule(_)))
        {
            return Ok(reply);
        }
        self.settle(input.track)?;
        let place = self.present(input.track)?;
        let run = self.talk.run(input.track).ok_or(ApplyError::Row)?;
        if input.run != run {
            return Ok(Refusal::WrongRun { current: run }.into());
        }
        if let Some(outcome) = ended(&self.talk, input.track) {
            return Ok(Refusal::Ended(outcome).into());
        }
        if step(&self.talk, place.step).is_none_or(|step| !step.is_ruling()) {
            return Ok(Refusal::NoRuling.into());
        }
        let options = &self
            .talk
            .current(input.track)
            .ok_or(ApplyError::Row)?
            .1
            .options;
        if input
            .choice
            .is_some_and(|choice| options.iter().all(|option| option.label != choice))
        {
            return Ok(Refusal::Form.into());
        }
        let reason = if input.reason.is_empty() {
            ""
        } else {
            match Text::parse(input.reason, 300) {
                Ok(text) => text.as_str(),
                Err(e) => return Ok(Refusal::Answer(e).into()),
            }
        };
        let id = self.push(
            place,
            self.talk.order,
            input.actor.door(),
            Action::Rule(input.id),
            Payload::Rule {
                choice: input.choice,
                lead: input.actor.lead(),
            },
            Some(reason.into()),
        )?;
        let close = Close {
            enough: true,
            timed_out: false,
            counted: vec![id],
            joined: vec![],
            tally: None,
            debts: vec![],
        };
        self.close(place, close)?;
        self.save_result(place, Some(Outcome::Ruled), Some((id, input.choice)))?;
        Ok(Reply::Saved(id))
    }

    fn stop(&mut self, input: Stop<'_>) -> Result<Reply, ApplyError> {
        if let Some(reason) = input.reason
            && let Err(e) = text::check_secrets([(Field::Reason, reason)])
        {
            return Ok(Refusal::Answer(e.into()).into());
        }
        if let Some(reply) = self.saved_call(&input.id, |action| matches!(action, Action::Stop(_)))
        {
            return Ok(reply);
        }
        self.settle(input.track)?;
        if let Some(outcome) = ended(&self.talk, input.track) {
            return Ok(Refusal::Ended(outcome).into());
        }
        let place = self.present(input.track)?;
        let body = match input.reason.map(|text| Text::parse(text, 300)).transpose() {
            Ok(body) => body.map(|t| t.as_str().into()),
            Err(e) => return Ok(Refusal::Answer(e).into()),
        };
        let n = self.push(
            place,
            self.talk.order,
            input.actor.door(),
            Action::Stop(input.id),
            Payload::Stop {
                lead: input.actor.lead(),
            },
            body,
        )?;
        self.save_result(place, Some(Outcome::Stopped), None)?;
        Ok(Reply::Saved(n))
    }

    fn silent(&mut self, input: &Silent) -> Result<Reply, ApplyError> {
        // A repeat can come after the act closed its own step.
        if let Some((place, order)) = input.at
            && let Some(&n) = self
                .talk
                .tracks
                .get(&input.track)
                .and_then(|track| track.laps.get(&(place.step, place.lap)))
                .filter(|lap| lap.place == place)
                .and_then(|lap| lap.silent.get(&input.seat))
            && self.talk.entry(n).is_some_and(|row| row.row.ord == order)
        {
            return Ok(Reply::Saved(n));
        }
        self.settle(input.track)?;
        if let Some(outcome) = ended(&self.talk, input.track) {
            return Ok(Refusal::Ended(outcome).into());
        }
        if !self.talk.seats.contains_key(&input.seat) {
            return Ok(Refusal::NoSeat.into());
        }
        let lap = self.talk.lap(input.track).ok_or(ApplyError::Row)?;
        let place = lap.place;
        if input.at.is_some_and(|at| at != (place, self.talk.order)) {
            return Ok(Refusal::Closed.into());
        }
        if let Some(&n) = lap.silent.get(&input.seat) {
            return Ok(Reply::Saved(n));
        }
        if !self.talk.can_be_silent(lap, input.seat) {
            return Ok(Refusal::NotDue.into());
        }
        if self.talk.is_full(1) {
            return Ok(Refusal::TalkFull.into());
        }
        let n = self.push(
            place,
            self.talk.order,
            input.actor.door(),
            Action::Silent(input.seat),
            Payload::Silent {
                lead: input.actor.lead(),
            },
            None,
        )?;
        self.settle(input.track)?;
        Ok(Reply::Saved(n))
    }
}

/// The seats for which an open round waits. A seat that is silent holds nothing. With no answer at
/// all, the round waits for each seat that can still give one.
fn holding(lap: &Lap, plan: &Start) -> Vec<SeatId> {
    let open = |seats: &[SeatId]| {
        seats
            .iter()
            .copied()
            .filter(|&seat| {
                !lap.latest.contains_key(&(seat, SLOT.into())) && !lap.silent.contains_key(&seat)
            })
            .collect::<Vec<_>>()
    };
    let seats = open(&plan.holds);
    if seats.is_empty() && has_no_answer(lap) {
        open(&plan.eligible)
    } else {
        seats
    }
}

/// No seat answered in this step. A second round exists only after an answer in the first one.
fn has_no_answer(lap: &Lap) -> bool {
    lap.place.lap == 1 && lap.latest.is_empty()
}

fn order_reply(entry: EntryNo, order: u32, value: &Order) -> Reply {
    Reply::Ordered {
        entry,
        order,
        restart: value.restart,
        voided: value.voided,
        after_release: value.after_release,
    }
}

fn printed_chars(text: &str) -> usize {
    text.split('\n')
        .map(|line| text::escape(line).chars().count() + 1)
        .sum::<usize>()
        .saturating_sub(1)
}

fn text_rows(rule: &SayRule, plan: &Start, seat: SeatId) -> usize {
    match rule.max {
        Maximum::Fixed(n) => usize::from(n),
        Maximum::Debts => plan.debts.iter().filter(|d| d.seat == seat).count(),
    }
}

struct Part<'a> {
    kind: String,
    act: Act,
    body: Option<&'a str>,
}

fn checked_act<'a>(
    talk: &Talk,
    code: Code,
    plan: &Start,
    step: &Step,
    input: CheckedAnswer<'a>,
) -> Result<Vec<Part<'a>>, Refusal> {
    let (word, rest) = input.opening();
    if text::starts_pass(word) {
        return if matches!(input.parse(), Ok(Answer::Pass)) {
            Ok(vec![Part {
                kind: "pass".into(),
                act: Act::Pass,
                body: None,
            }])
        } else {
            Err(Fault::Pass.into())
        };
    }
    let rule = step
        .rules(code.place.lap)
        .find(|rule| {
            // Only a vote has a list of scores, so the list alone names its rule.
            let is_list = word.is_empty() && rest == Rest::Scores;
            rule.kind == word || is_list && matches!(rule.form, Form::Score { .. })
        })
        .ok_or(Fault::Word)?;
    let answer = match (&rule.form, rest) {
        (Form::Text { .. }, Rest::Nothing)
        | (Form::Score { .. }, Rest::Scores)
        | (Form::Number { .. }, Rest::Words) => input.parse()?,
        (Form::Text { to: None, .. }, Rest::Words) => input.parse_same_line()?,
        (Form::Text { .. }, _) | (Form::Score { .. }, Rest::ScoresAndWords) => {
            return Err(Fault::SameLine.into());
        }
        (Form::Score { .. }, _) => return Err(Fault::Numbers.into()),
        (Form::Number { .. }, _) => return Err(Fault::Number.into()),
        (Form::Pick { .. }, _) => return Err(Fault::Word.into()),
    };
    match (&rule.form, answer) {
        (
            Form::Score {
                range,
                reason,
                same: takes_same,
                ..
            },
            Answer::Score {
                scores,
                because,
                same,
                reason: body,
                ..
            },
        ) => {
            if scores.len() != plan.options.len()
                || plan.options.iter().any(|o| {
                    !scores
                        .get(&o.label)
                        .is_some_and(|v| (range.0..=range.1).contains(v))
                })
            {
                return Err(Fault::Numbers.into());
            }
            if !same.is_empty() && !takes_same {
                return Err(Fault::NoSame.into());
            }
            let is_option = |letter: &OptionId| plan.options.iter().any(|o| o.label == *letter);
            if !same.iter().flat_map(Join::options).all(is_option) {
                return Err(Fault::Same.into());
            }
            body.check_limit(usize::from(*reason))?;
            citations(talk, code, plan, rule, &because)?;
            Ok(vec![Part {
                kind: rule.kind.clone(),
                act: Act::Score {
                    scores,
                    because,
                    same,
                },
                body: Some(body.as_str()),
            }])
        }
        (
            Form::Number { reason },
            Answer::Number {
                value,
                because,
                reason: body,
                ..
            },
        ) => {
            body.check_limit(usize::from(*reason))?;
            citations(talk, code, plan, rule, &because)?;
            Ok(vec![Part {
                kind: rule.kind.clone(),
                act: Act::Number { value, because },
                body: Some(body.as_str()),
            }])
        }
        (Form::Number { .. }, _) => Err(Fault::Number.into()),
        (Form::Text { chars, to, effect }, Answer::Texts { parts, .. }) => {
            let max = text_rows(rule, plan, code.seat);
            if parts.is_empty() || parts.len() > max {
                return Err(Fault::ManyTexts(max).into());
            }
            let mut answered = BTreeSet::new();
            parts
                .into_iter()
                .map(|p| {
                    p.text.check_limit(usize::from(*chars))?;
                    citations(talk, code, plan, rule, &p.because)?;
                    let owed = *effect == Effect::Answer;
                    // An item has a letter. Each other entry, and each debt, has a number.
                    let has_letter =
                        |kind: &str| !owed && talk.format().use_of(kind) == Some(Use::Item);
                    let target = match (to.as_deref(), p.to) {
                        (None, None) => None,
                        // A seat writes only for the item that it got.
                        (Some(_), Some(Target::Option(label)))
                            if step.deal.is_some() && talk.side(code.seat) != Some(label) =>
                        {
                            return Err(Fault::To.into());
                        }
                        (Some(kind), Some(target))
                            if has_letter(kind) == matches!(target, Target::Option(_)) =>
                        {
                            let id =
                                named(talk, code, plan, kind, owed, target).ok_or(Fault::To)?;
                            let id = first_text(talk, code.place.track, id);
                            if owed && !answered.insert(id) {
                                return Err(Fault::To.into());
                            }
                            Some(id)
                        }
                        _ => return Err(Fault::To.into()),
                    };
                    Ok(Part {
                        kind: rule.kind.clone(),
                        act: Act::Text {
                            target,
                            because: p.because,
                        },
                        body: Some(p.text.as_str()),
                    })
                })
                .collect()
        }
        _ => Err(Fault::Word.into()),
    }
}

fn citations(
    talk: &Talk,
    code: Code,
    plan: &Start,
    rule: &SayRule,
    because: &[EntryNo],
) -> Result<(), Refusal> {
    if because.is_empty() {
        return Ok(());
    }
    let rule = rule.because.as_ref().ok_or(Fault::Because)?;
    if because.len() > usize::from(rule.max) {
        return Err(Fault::ManyFacts(rule.max).into());
    }
    if because
        .iter()
        .any(|&id| named(talk, code, plan, &rule.kind, false, Target::Entry(id)).is_none())
    {
        return Err(Fault::Because.into());
    }
    Ok(())
}

/// The entry that a part names, if the hall gave it to this seat. A letter comes from the start
/// row, an owed entry from the debts of the seat, and each other entry from a page that it got.
/// The caller gets no reason, because a reason can show that a hidden entry exists.
fn named(
    talk: &Talk,
    code: Code,
    plan: &Start,
    kind: &str,
    owed: bool,
    target: Target,
) -> Option<EntryNo> {
    let id = match target {
        Target::Option(label) => {
            let line = plan.options.iter().find(|line| line.label == label)?;
            return Some(line.entry);
        }
        Target::Entry(id) => id,
    };
    let entry = talk.entry(id)?;
    let row = &entry.row;
    if let Some(group) = talk.late_collect_group(entry)
        && !talk.ballots_released(row.place.track)
        && group != talk.roster()?.group(code.seat)
    {
        return None;
    }
    let fits =
        matches!(&row.action, Action::Say { kind: k, .. } if k == kind) && talk.in_force(row.place);
    let given = if owed {
        plan.debts
            .iter()
            .any(|debt| debt.seat == code.seat && debt.objection == id)
    } else {
        was_shown(talk, code.seat, id)
    };
    (fits && given).then_some(id)
}

fn was_shown(talk: &Talk, seat: SeatId, id: EntryNo) -> bool {
    talk.seats
        .get(&seat)
        .into_iter()
        .flat_map(|log| &log.shown)
        .filter_map(|&n| talk.entry(n))
        .any(|row| matches!(&row.row.data.value, Payload::Shown(shown) if shown.ids.contains(&id)))
}

impl Tx<'_> {
    fn settle(&mut self, track: TrackId) -> Result<(), ApplyError> {
        if self.talk.open.is_none() || ended(&self.talk, track).is_some() {
            return Ok(());
        }
        let bounds = self
            .talk
            .format()
            .steps()
            .len()
            .checked_mul(usize::from(self.talk.format().laps()))
            .ok_or(ApplyError::Rules)?;
        for _ in 0..bounds {
            let lap = self.talk.lap(track).ok_or(ApplyError::Row)?;
            let place = lap.place;
            if lap.close.is_some() {
                return Err(ApplyError::Row);
            }
            let plan = self.talk.start(lap).ok_or(ApplyError::Row)?;
            let def = step(&self.talk, place.step).ok_or(ApplyError::Rules)?;
            let roster = self.talk.roster().ok_or(ApplyError::Row)?;
            let (used, run_used) = self.talk.time_used(track).ok_or(ApplyError::Row)?;
            let timed_out = used.checked_add(self.delta).ok_or(ApplyError::Time)? >= plan.limit
                || run_used.checked_add(self.delta).ok_or(ApplyError::Time)? >= roster.run_limit;
            let is_ruling = def.is_ruling();
            if !timed_out && (is_ruling || !holding(lap, plan).is_empty()) {
                return Ok(());
            }
            // Nobody is left who can answer, so also a step that needs no answer can not go on.
            let all_silent = !timed_out && !plan.eligible.is_empty() && has_no_answer(lap);
            let last = vote_steps(&self.talk)?.1;
            // One silent seat does not end the talk for the role with many seats.
            let can_end = !self.talk.format().role(def).is_some_and(Role::is_single);
            let short = def.close.short;
            let is_item_step = makes_items(&self.talk, def);
            let again = def.again.as_ref().is_some_and(|name| *name == def.name)
                && place.lap < self.talk.format().laps();
            let round = Place {
                lap: place.lap.checked_add(1).ok_or(ApplyError::Rules)?,
                ..place
            };
            let after = Place {
                step: place.step.checked_add(1).ok_or(ApplyError::Rules)?,
                lap: 1,
                ..place
            };
            let next = if again { round } else { after };
            let close = make_close(&self.talk, lap, plan, def, timed_out, next, self.env.seed)?;
            let enough = close.enough;
            let new_debts = !close.debts.is_empty();
            self.close(place, close)?;
            if is_ruling {
                return self.save_result(place, Some(Outcome::NoRuling), None);
            }
            if can_end && (all_silent || (!enough && short == Short::Stop)) {
                return self.save_result(place, Some(Outcome::TooFew), None);
            }
            // Enough seats looked and found nothing, so the vote has no question.
            if is_item_step && enough && items(&self.talk, track)?.is_empty() {
                return self.save_result(place, Some(Outcome::Answered), None);
            }
            if place.step == last {
                if roster_ruling(&self.talk)? {
                    self.save_result(place, None, None)?;
                } else {
                    let tally = tally_for(&self.talk, track, last).ok_or(ApplyError::Row)?;
                    let outcome = match (self.talk.format().result().count, &tally.top[..]) {
                        // Nothing wins here, so each counted ballot is a part of the answer.
                        (Count::Each | Count::Median, _) if enough && !tally.counted.is_empty() => {
                            Outcome::Answered
                        }
                        (_, []) => Outcome::TooFew,
                        (_, [_]) => Outcome::Answered,
                        _ => Outcome::Tied,
                    };
                    return self.save_result(place, Some(outcome), None);
                }
            }
            self.start(if new_debts { next } else { after }, false)?;
        }
        Err(ApplyError::Rules)
    }

    fn close(&mut self, place: Place, close: Close) -> Result<EntryNo, ApplyError> {
        self.push(
            place,
            self.talk.order,
            Door::Engine,
            Action::Close,
            Payload::Close(close),
            None,
        )
    }

    fn start(&mut self, place: Place, restarted: bool) -> Result<(), ApplyError> {
        let plan = make_start(&self.talk, place, restarted, self.env.seed)?;
        self.record(place, "start", Payload::Start(plan))?;
        Ok(())
    }

    fn save_result(
        &mut self,
        place: Place,
        outcome: Option<Outcome>,
        ruling: Option<(EntryNo, Option<OptionId>)>,
    ) -> Result<(), ApplyError> {
        let (first, last) = vote_steps(&self.talk)?;
        let open_objections = open_objections(&self.talk, place.track);
        let facts_not_shown = facts_not_shown(&self.talk, place.track);
        let result = ResultData {
            first: first
                .and_then(|step| tally_for(&self.talk, place.track, step))
                .cloned(),
            last: tally_for(&self.talk, place.track, last).cloned(),
            outcome,
            ruling,
            open_objections,
            facts_not_shown,
        };
        self.record(place, "result", Payload::Result(result))?;
        Ok(())
    }
}

fn roster_ruling(talk: &Talk) -> Result<bool, ApplyError> {
    Ok(talk.roster().ok_or(ApplyError::Row)?.ruling)
}

fn domain(kind: &str, place: Place, item: Option<EntryNo>) -> Vec<u8> {
    format!(
        "{kind}:{}:{}:{}:{}:{}:{}:",
        place.run,
        place.step,
        place.lap,
        place.track.panel,
        place.track.grp,
        item.map_or(0, EntryNo::get)
    )
    .into_bytes()
}

fn make_start(
    talk: &Talk,
    place: Place,
    restarted: bool,
    seed: &[u8; 32],
) -> Result<Start, ApplyError> {
    let def = step(talk, place.step).ok_or(ApplyError::Rules)?;
    let roster = talk.roster().ok_or(ApplyError::Row)?;
    let track = talk.tracks.get(&place.track).ok_or(ApplyError::Row)?;
    let prior_round = place
        .lap
        .checked_sub(1)
        .and_then(|n| track.laps.get(&(place.step, n)));
    let owes = def.rules(place.lap).any(|rule| rule.answers().is_some());
    let debts = track
        .laps
        .range(..(place.step, place.lap))
        .next_back()
        .and_then(|(_, lap)| talk.closed(lap))
        .map_or_else(Vec::new, |close| close.debts.clone());
    let options = items(talk, place.track)?;
    let (lot, mut eligible) = if def.is_ruling() {
        (Vec::new(), Vec::new())
    } else if let Some(prior) = prior_round {
        let start = talk.start(prior).ok_or(ApplyError::Row)?;
        (start.lot.clone(), start.eligible.clone())
    } else {
        asked_seats(talk, place, def, seed)?
    };
    if owes {
        eligible.retain(|&seat| debts.iter().any(|debt| debt.seat == seat));
    }
    let mut holds: Vec<_> = eligible
        .iter()
        .copied()
        .filter(|seat| restarted || !silent(talk, place, *seat))
        .collect();
    let asked = u16::try_from(eligible.len()).map_err(|_| ApplyError::Rules)?;
    // A vote with fewer ballots than it needs ends the talk, so a few seats do not close it alone.
    let least = if def.kind == StepKind::Vote {
        def.close.need.required(asked)
    } else {
        1
    };
    if holds.len() < usize::from(least) {
        holds.clone_from(&eligible);
    }
    let voters = if def.is_ruling() {
        u16::from(roster.ruling)
    } else {
        asked
    };
    let limit = step_limit(def, voters, roster.width);
    let discussion = texts(talk, place.track, |kind| {
        matches!(talk.format().use_of(kind), Some(Use::Against | Use::Answer))
    });
    let mut deals = group_deals(talk, place, &eligible, &discussion, seed)?.into_iter();
    let facts = deals.next().ok_or(ApplyError::Row)?;
    Ok(Start {
        lot,
        eligible,
        holds,
        limit,
        options,
        facts,
        debts,
        discussion,
        more: deals.collect(),
    })
}

/// The facts on a card can show what a discussion names, so each group has a deal of its own.
fn group_deals(
    talk: &Talk,
    place: Place,
    eligible: &[SeatId],
    discussion: &[EntryNo],
    seed: &[u8; 32],
) -> Result<Vec<Deal>, ApplyError> {
    let def = step(talk, place.step).ok_or(ApplyError::Rules)?;
    let roster = talk.roster().ok_or(ApplyError::Row)?;
    (1..=roster.groups)
        .map(|group| {
            let is_member = |seat: &SeatId| roster.group(*seat) == group;
            let readers: Vec<_> = eligible.iter().copied().filter(is_member).collect();
            let wrote = |id: &EntryNo| {
                talk.entry(*id)
                    .and_then(row_seat)
                    .is_some_and(|s| is_member(&s))
            };
            let texts: Vec<_> = discussion.iter().copied().filter(wrote).collect();
            make_deal(talk, place, def, &readers, &texts, seed)
        })
        .collect()
}

/// The lot of all seats of the role, and the seats that the first round of a step asks.
fn asked_seats(
    talk: &Talk,
    place: Place,
    def: &Step,
    seed: &[u8; 32],
) -> Result<(Vec<SeatId>, Vec<SeatId>), ApplyError> {
    let roster = talk.roster().ok_or(ApplyError::Row)?;
    let n = u16::try_from(roster.seats.len()).map_err(|_| ApplyError::Rules)?;
    let lot = pick::lot(
        seed,
        &domain("seats", place, None),
        roster.role_seats(talk.format(), def).iter().copied(),
        |s| u64::from(SeatId::get(s)),
    );
    if def.who.scope != Scope::Panel {
        let take = talk
            .format()
            .asked(def, n, distinct_given(talk), roster.groups)
            .ok_or(ApplyError::Rules)?;
        let asked = lot.iter().take(usize::from(take)).copied().collect();
        return Ok((lot, asked));
    }
    // There is one lot, and each group takes its own panel from it.
    let role = talk.format().role(def).ok_or(ApplyError::Rules)?;
    let mut asked = Vec::new();
    for group in 1..=roster.groups {
        let members = || {
            lot.iter()
                .copied()
                .filter(|&seat| roster.group(seat) == group)
        };
        let size = u16::try_from(members().count())
            .ok()
            .and_then(|n| role.panel_size(n))
            .ok_or(ApplyError::Rules)?;
        asked.extend(members().take(usize::from(size)));
    }
    Ok((lot, asked))
}

/// Each seat of the step that deals gets one item. The lot goes around the items, so each item gets
/// as many seats as another one, or one more.
fn draw_sides(
    talk: &Talk,
    roster: &Roster,
    place: Place,
    items: usize,
    seed: &[u8; 32],
) -> BTreeMap<SeatId, OptionId> {
    let mut steps = talk.format().steps().iter();
    let Some(def) = steps.find(|step| step.deal.is_some()) else {
        return BTreeMap::new();
    };
    let labels: Vec<_> = (0..items).filter_map(OptionId::new).collect();
    pick::lot(
        seed,
        &domain("sides", place, None),
        roster.role_seats(talk.format(), def).iter().copied(),
        |s| u64::from(s.get()),
    )
    .into_iter()
    .zip(labels.into_iter().cycle())
    .collect()
}

fn silent(talk: &Talk, place: Place, seat: SeatId) -> bool {
    let Some(track) = talk.tracks.get(&place.track) else {
        return false;
    };
    let key = (seat, SLOT.into());
    let acted = |lap: &Lap| lap.latest.contains_key(&key);
    if track
        .laps
        .range((place.step, 0)..(place.step, place.lap))
        .any(|(_, lap)| acted(lap))
    {
        return false;
    }
    let prior = track
        .laps
        .range(..(place.step, 0))
        .rev()
        .find(|(_, lap)| talk.start(lap).is_some_and(|s| s.eligible.contains(&seat)));
    prior.is_some_and(|(&(step, _), _)| {
        !track
            .laps
            .range((step, 0)..=(step, u16::MAX))
            .any(|(_, lap)| acted(lap))
    })
}

fn make_deal(
    talk: &Talk,
    place: Place,
    def: &Step,
    eligible: &[SeatId],
    discussion: &[EntryNo],
    seed: &[u8; 32],
) -> Result<Deal, ApplyError> {
    let is_dealt = |kind: &String| {
        talk.format().use_of(kind) == Some(Use::Material)
            && def.show.iter().flatten().any(|shown| shown == kind)
    };
    if !def.show.iter().flatten().any(is_dealt) {
        return Ok(Deal::default());
    }
    let n = talk.roster().ok_or(ApplyError::Row)?.seats.len();
    let last = vote_steps(talk)?.1;
    let mut facts: Vec<_> = joined(talk, place.track)
        .filter_map(|joined| joined.first().map(|&head| (head, joined)))
        .flat_map(|(head, joined)| joined.iter().map(move |&id| (head, id)))
        .filter_map(|(head, id)| {
            let row = talk.entry(id)?;
            let Action::Say { kind, key, .. } = &row.row.action else {
                return None;
            };
            is_dealt(kind).then_some(Fact {
                id,
                author: key.seat,
                joined: head,
            })
        })
        .collect();
    // Each reader of an objection needs its target. The last vote also gets the named texts.
    let named_set: BTreeSet<_> = discussion
        .iter()
        .filter_map(|&id| talk.entry(id))
        .flat_map(|row| {
            let because = match &row.row.data.value {
                Payload::Say(Act::Text { because, .. }) if place.step == last => because.as_slice(),
                _ => &[],
            };
            row_target(row).into_iter().chain(because.iter().copied())
        })
        .collect();
    let unlisted: Vec<_> = named_set
        .iter()
        .filter(|id| facts.iter().all(|f| f.id != **id))
        .filter_map(|&id| {
            let Action::Say { key, kind, .. } = &talk.entry(id)?.row.action else {
                return None;
            };
            is_dealt(kind).then_some(Fact {
                id,
                author: key.seat,
                joined: id,
            })
        })
        .collect();
    facts.extend(unlisted);
    let lot = pick::lot(
        seed,
        &domain("facts", place, None),
        facts.iter().map(|f| f.id),
        EntryNo::get,
    );
    let named: Vec<_> = lot
        .iter()
        .copied()
        .filter(|id| named_set.contains(id))
        .collect();
    let group = def.kind == StepKind::Discuss && n > pick::ALL_FACTS_UP_TO;
    let common = if group {
        pick::common(&facts, &lot, eligible)
    } else {
        Vec::new()
    };
    let by_seat = pick::deal(&facts, &lot, eligible, n, group.then_some(&common), &named);
    Ok(Deal {
        lot,
        common,
        by_seat,
        named,
    })
}

fn make_close(
    talk: &Talk,
    lap: &Lap,
    plan: &Start,
    def: &Step,
    timed_out: bool,
    next: Place,
    seed: &[u8; 32],
) -> Result<Close, ApplyError> {
    let asked = u16::try_from(plan.eligible.len()).map_err(|_| ApplyError::Rules)?;
    let required = usize::from(def.close.need.required(asked));
    if def.is_ruling() {
        return Ok(Close {
            enough: false,
            timed_out,
            counted: vec![],
            joined: vec![],
            tally: None,
            debts: vec![],
        });
    }
    if def.kind == StepKind::Vote {
        let mut ids: Vec<_> = lap.latest.values().map(|act| act.first).collect();
        ids.sort_unstable();
        let rule = talk.format().result().count;
        let (tally, enough) = if rule == Count::Median {
            let ballots: Vec<_> = ids.iter().filter_map(|&id| number(talk, id)).collect();
            let enough = ballots.len() >= required;
            (count::median(&ballots, enough), enough)
        } else {
            let ballots: Vec<_> = ids.iter().filter_map(|&id| ballot(talk, id)).collect();
            let enough = ballots.len() >= required;
            let options: Vec<_> = plan.options.iter().map(|o| o.label).collect();
            let has_top = enough && rule == Count::Points;
            (count::tally(&options, &ballots, has_top), enough)
        };
        return Ok(Close {
            enough,
            timed_out,
            counted: tally.counted.clone(),
            joined: vec![],
            tally: Some(tally),
            debts: vec![],
        });
    }
    let mut ids = lap
        .latest
        .values()
        .flat_map(|&act| talk.act_parts(act))
        .map(|row| row.n)
        .collect::<Vec<_>>();
    ids.sort_unstable();
    let is_item_step = makes_items(talk, def);
    let mut join_ids = if def.close.given {
        talk.given.clone()
    } else {
        Vec::new()
    };
    // The letters follow this order, so it must not show who wrote first.
    if is_item_step {
        let ranks: BTreeMap<_, _> = plan
            .lot
            .iter()
            .enumerate()
            .map(|(i, &seat)| (seat, i))
            .collect();
        ids.sort_by_key(|&id| {
            talk.entry(id)
                .and_then(row_seat)
                .and_then(|seat| ranks.get(&seat))
        });
    }
    if def.kind == StepKind::Collect {
        join_ids.extend(&ids);
    }
    let joined = join(talk, &join_ids);
    let enough = if def.close.given {
        joined.len() >= required
    } else {
        lap.latest.len() >= required
    };
    if is_item_step {
        ids = joined.iter().flatten().copied().collect();
    }
    let debts = assign_debts(
        talk,
        lap.place,
        next,
        plan,
        first_texts(&ids, &joined),
        seed,
    )?;
    Ok(Close {
        enough,
        timed_out,
        counted: ids,
        joined,
        tally: None,
        debts,
    })
}

/// Equal texts count as one, and the first one stands for all. Two texts with two targets are not
/// equal.
fn join(talk: &Talk, ids: &[EntryNo]) -> Vec<Vec<EntryNo>> {
    let mut by_form = BTreeMap::<(String, Option<EntryNo>), usize>::new();
    let mut groups: Vec<Vec<EntryNo>> = Vec::new();
    for &id in ids {
        let Some(row) = talk.entry(id) else {
            continue;
        };
        let Some(text) = row.body.as_deref() else {
            continue;
        };
        let form = (normal_form(text), row_target(row));
        let index = *by_form.entry(form).or_insert(groups.len());
        if let Some(group) = groups.get_mut(index) {
            group.push(id);
        } else {
            groups.push(vec![id]);
        }
    }
    groups
}

/// The texts without the ones that only repeat an equal text.
fn first_texts<'a>(
    ids: &'a [EntryNo],
    joined: &[Vec<EntryNo>],
) -> impl Iterator<Item = EntryNo> + use<'a> {
    let repeats: BTreeSet<_> = joined
        .iter()
        .flat_map(|group| group.iter().skip(1))
        .copied()
        .collect();
    ids.iter().copied().filter(move |id| !repeats.contains(id))
}

/// The first one of the texts that are equal to this one.
fn first_text(talk: &Talk, track: TrackId, id: EntryNo) -> EntryNo {
    joined(talk, track)
        .find(|group| group.contains(&id))
        .and_then(|group| group.first())
        .copied()
        .unwrap_or(id)
}

fn joined(talk: &Talk, track: TrackId) -> impl Iterator<Item = &Vec<EntryNo>> {
    talk.tracks
        .get(&track)
        .into_iter()
        .flat_map(|track| track.laps.values())
        .filter_map(|lap| talk.closed(lap))
        .flat_map(|close| &close.joined)
}

pub fn normal_form(text: &str) -> String {
    let mut form = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    form.truncate(
        form.trim_end_matches(|c: char| ".!?,;:".contains(c) || c.is_whitespace())
            .len(),
    );
    form
}

fn distinct_given(talk: &Talk) -> usize {
    join(talk, &talk.given).len()
}

fn makes_items(talk: &Talk, def: &Step) -> bool {
    def.kind == StepKind::Collect
        && def
            .say
            .iter()
            .any(|say| talk.format().use_of(&say.kind) == Some(Use::Item))
}

/// The items of the present run, with their letters. It never drops one, because the seats would
/// not see it.
fn items(talk: &Talk, id: TrackId) -> Result<Vec<OptionLine>, ApplyError> {
    let closed = talk
        .tracks
        .get(&id)
        .into_iter()
        .flat_map(|t| t.laps.values())
        .find(|lap| step(talk, lap.place.step).is_some_and(|def| makes_items(talk, def)))
        .and_then(|lap| talk.closed(lap));
    let given = join(talk, &talk.given);
    let groups = closed.map_or(given.as_slice(), |close| close.joined.as_slice());
    if groups.len() > check::MOST_ITEMS {
        return Err(ApplyError::Rules);
    }
    groups
        .iter()
        .filter_map(|group| group.first())
        .enumerate()
        .map(|(index, &entry)| {
            let label = OptionId::new(index).ok_or(ApplyError::Rules)?;
            Ok(OptionLine { label, entry })
        })
        .collect()
}

fn ballot(talk: &Talk, id: EntryNo) -> Option<Ballot<'_>> {
    let Payload::Say(Act::Score {
        scores, because, ..
    }) = &talk.entry(id)?.row.data.value
    else {
        return None;
    };
    Some(Ballot {
        id,
        scores,
        because,
    })
}

/// A ballot with a number.
fn number(talk: &Talk, id: EntryNo) -> Option<(EntryNo, u64)> {
    let Payload::Say(Act::Number { value, .. }) = &talk.entry(id)?.row.data.value else {
        return None;
    };
    Some((id, *value))
}

fn tally_for(talk: &Talk, track: TrackId, step: u16) -> Option<&Tally> {
    let lap = talk.tracks.get(&track)?.laps.get(&(step, 1))?;
    talk.closed(lap)?.tally.as_ref()
}

/// The counted texts of some kinds.
fn texts(talk: &Talk, track: TrackId, is_wanted: impl Fn(&str) -> bool) -> Vec<EntryNo> {
    talk.tracks
        .get(&track)
        .into_iter()
        .flat_map(|t| t.laps.values())
        .filter_map(|lap| talk.closed(lap))
        .flat_map(|close| &close.counted)
        .copied()
        .filter(|&id| talk.entry(id).and_then(row_kind).is_some_and(&is_wanted))
        .collect()
}

/// Each text that the next round answers gets one seat of that round, from the group of its writer:
/// the author of its target, or one by lot. With no such seat the text stays open.
fn assign_debts(
    talk: &Talk,
    place: Place,
    next: Place,
    plan: &Start,
    ids: impl Iterator<Item = EntryNo>,
    seed: &[u8; 32],
) -> Result<Vec<Debt>, ApplyError> {
    let Some(def) = step(talk, next.step) else {
        return Ok(Vec::new());
    };
    let Some(kind) = def.rules(next.lap).find_map(SayRule::answers) else {
        return Ok(Vec::new());
    };
    let roster = talk.roster().ok_or(ApplyError::Row)?;
    let seats = if next.step == place.step {
        plan.eligible.clone()
    } else {
        asked_seats(talk, next, def, seed)?.1
    };
    let mut debts = Vec::new();
    for id in ids {
        let row = talk.entry(id).ok_or(ApplyError::Row)?;
        if row_kind(row) != Some(kind) {
            continue;
        }
        let writer = row_seat(row).ok_or(ApplyError::Row)?;
        // The other groups do not see this text, so none of their seats can answer it.
        let seats = seats
            .iter()
            .copied()
            .filter(|&seat| roster.group(seat) == roster.group(writer))
            .collect::<Vec<_>>();
        let author = row_target(row)
            .and_then(|target| talk.entry(target))
            .and_then(row_seat)
            .filter(|seat| seats.contains(seat));
        let lot = if author.is_none() {
            pick::lot(
                seed,
                &domain("debt", place, Some(id)),
                seats.into_iter().filter(|&seat| seat != writer),
                |s| u64::from(s.get()),
            )
        } else {
            Vec::new()
        };
        if let Some(seat) = author.or_else(|| lot.first().copied()) {
            debts.push(Debt {
                objection: id,
                seat,
                lot,
            });
        }
    }
    Ok(debts)
}

fn row_seat(row: &Saved) -> Option<SeatId> {
    match &row.row.action {
        Action::Say { key, .. } => Some(key.seat),
        _ => None,
    }
}

/// The kind of the text of a seat.
fn row_kind(row: &Saved) -> Option<&str> {
    match &row.row.action {
        Action::Say { kind, .. } => Some(kind),
        _ => None,
    }
}

fn row_target(row: &Saved) -> Option<EntryNo> {
    match &row.row.data.value {
        Payload::Say(Act::Text { target, .. }) => *target,
        _ => None,
    }
}

/// Each text that needed an answer and has none.
fn open_objections(talk: &Talk, track: TrackId) -> Vec<EntryNo> {
    let answers = texts(talk, track, |kind| {
        talk.format().use_of(kind) == Some(Use::Answer)
    });
    let answered: BTreeSet<_> = answers
        .into_iter()
        .filter_map(|id| row_target(talk.entry(id)?))
        .collect();
    let needed = texts(talk, track, |kind| {
        talk.format().answered().any(|answered| answered == kind)
    });
    needed
        .into_iter()
        .filter(|&id| first_text(talk, track, id) == id && !answered.contains(&id))
        .collect()
}

fn facts_not_shown(talk: &Talk, id: TrackId) -> usize {
    let Some(track) = talk.tracks.get(&id) else {
        return 0;
    };
    let facts: BTreeSet<_> = texts(talk, id, |kind| {
        talk.format().use_of(kind) == Some(Use::Material)
    })
    .into_iter()
    .collect();
    let group: BTreeSet<_> = track
        .laps
        .values()
        .filter(|lap| step(talk, lap.place.step).is_some_and(|def| def.kind == StepKind::Discuss))
        .filter_map(|lap| talk.start(lap))
        .flat_map(|start| &start.eligible)
        .copied()
        .collect();
    let shown: BTreeSet<_> = group
        .iter()
        .filter_map(|s| talk.seats.get(s))
        .flat_map(|log| &log.shown)
        .filter_map(|&n| talk.entry(n))
        .filter(|r| talk.in_force(r.row.place))
        .filter_map(|row| match &row.row.data.value {
            Payload::Shown(shown) => Some(&shown.ids),
            _ => None,
        })
        .flatten()
        .copied()
        .collect();
    let mut unseen: BTreeSet<_> = facts.difference(&shown).copied().collect();
    let mut missed = 0;
    for group in joined(talk, id) {
        let before = unseen.len();
        for id in group {
            unseen.remove(id);
        }
        if unseen.len() < before
            && !group
                .iter()
                .any(|id| facts.contains(id) && shown.contains(id))
        {
            missed += 1;
        }
    }
    missed + unseen.len()
}
