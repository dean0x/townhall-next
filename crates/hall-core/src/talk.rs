//! The state rebuilt from saved rows.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::count::Tally;
use crate::entry::{
    Action, Arrival, Door, Entry, EntryNo, PartKey, Place, RequestId, Row, SeatId, TalkId, TrackId,
};
use crate::format::{Format, Step, StepKind};
use crate::text::{Join, OptionId};

/// The rules number of a new talk. This build knows each number from 1 to this one.
pub const RULES: u32 = 3;
pub const MAIN: TrackId = TrackId { panel: 0, grp: 0 };
pub const SLOT: &str = "";
pub(crate) const MOST_WIDTH: u16 = 50;
pub(crate) const MOST_GROUPS: u16 = 3;
/// The most rows of one talk, and the most bytes of one field of a row. The store takes no more.
pub const MOST_ROWS: u32 = 100_000;
pub const MOST_BYTES: usize = 1024 * 1024;
/// The most rows of one seat. All seats together use at most half of the rows of the talk.
const MOST_SEAT_ROWS: usize = 200;
const ALL_SEAT_ROWS: usize = MOST_ROWS as usize / 2;
/// Seats and orders leave these rows free, so each open round can close and a stop is saved.
const LAST_ROWS: usize = 100;
const CHUNK: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Outcome {
    Ruled,
    Answered,
    Tied,
    NoRuling,
    TooFew,
    Stopped,
}

impl Outcome {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ruled => "RULED",
            Self::Answered => "ANSWERED",
            Self::Tied => "TIED",
            Self::NoRuling => "NO_RULING",
            Self::TooFew => "TOO_FEW",
            Self::Stopped => "STOPPED",
        }
    }
}

// An unknown field can hold a rule about who sees which text. So it is an error.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Roster {
    pub seats: Vec<SeatId>,
    pub width: u16,
    pub ruling: bool,
    pub stay: bool,
    pub run_limit: Duration,
    pub format_sum: [u8; 32],
    /// The item that each seat defends, if a step of the format deals them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sides: BTreeMap<SeatId, OptionId>,
    /// The number of blind groups. A row that does not name it has one.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub groups: u16,
}

fn one() -> u16 {
    1
}

fn is_one(n: &u16) -> bool {
    *n == 1
}

impl Roster {
    /// The group of a seat, from 1. No row can change it later.
    pub fn group(&self, seat: SeatId) -> u16 {
        (seat.get() - 1) % self.groups + 1
    }

    /// A role with one seat has the last seat.
    pub(crate) fn role_seats(&self, format: &Format, step: &Step) -> &[SeatId] {
        let single = usize::from(format.single_seats());
        let (many, last) = self.seats.split_at(self.seats.len().saturating_sub(single));
        if format.role(step).is_some_and(|role| role.is_single()) {
            last
        } else {
            many
        }
    }

    fn sides_fit(&self, format: &Format) -> bool {
        let Some(step) = format.steps().iter().find(|step| step.deal.is_some()) else {
            return self.sides.is_empty();
        };
        let seats = self.role_seats(format, step);
        self.sides.len() == seats.len() && seats.iter().all(|seat| self.sides.contains_key(seat))
    }

    /// Only the start row has the letters to compare with the saved sides.
    fn has_defenders(&self, options: &[OptionLine]) -> bool {
        if self.sides.is_empty() {
            return true;
        }
        let mut counts = BTreeMap::new();
        for &side in self.sides.values() {
            *counts.entry(side).or_insert(0_usize) += 1;
        }
        counts.len() == options.len()
            && options
                .iter()
                .all(|line| counts.remove(&line.label).is_some_and(|n| n >= 2))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OptionLine {
    pub label: OptionId,
    pub entry: EntryNo,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Deal {
    pub lot: Vec<EntryNo>,
    pub common: Vec<EntryNo>,
    pub by_seat: BTreeMap<SeatId, Vec<EntryNo>>,
    pub named: Vec<EntryNo>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Debt {
    pub objection: EntryNo,
    pub seat: SeatId,
    pub lot: Vec<SeatId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Start {
    pub lot: Vec<SeatId>,
    pub eligible: Vec<SeatId>,
    pub holds: Vec<SeatId>,
    pub limit: Duration,
    pub options: Vec<OptionLine>,
    pub facts: Deal,
    pub debts: Vec<Debt>,
    pub discussion: Vec<EntryNo>,
    /// The deals of the groups after the first one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<Deal>,
}

impl Start {
    /// The deal of a group. The first group has `facts`.
    pub fn deal(&self, group: u16) -> Option<&Deal> {
        match usize::from(group).checked_sub(2) {
            None => Some(&self.facts),
            Some(index) => self.more.get(index),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Act {
    Pass,
    Text {
        target: Option<EntryNo>,
        because: Vec<EntryNo>,
    },
    Score {
        scores: BTreeMap<OptionId, i16>,
        because: Vec<EntryNo>,
        /// The groups of options that the voter names as the same.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        same: Vec<Join>,
    },
    Number {
        value: u64,
        because: Vec<EntryNo>,
    },
}

impl Act {
    /// Whether the act has a value that stays sealed. A new kind of act is a ballot by default.
    pub fn is_ballot(&self) -> bool {
        !matches!(self, Self::Pass | Self::Text { .. })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Close {
    pub enough: bool,
    pub timed_out: bool,
    pub counted: Vec<EntryNo>,
    pub joined: Vec<Vec<EntryNo>>,
    pub tally: Option<Tally>,
    pub debts: Vec<Debt>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Shown {
    pub page: u16,
    pub ids: Vec<EntryNo>,
    pub act_card: bool,
    pub version: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Order {
    pub restart: Option<u16>,
    pub retired: Option<u32>,
    pub voided: usize,
    pub after_release: bool,
    pub lead: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResultData {
    pub first: Option<Tally>,
    pub last: Option<Tally>,
    pub outcome: Option<Outcome>,
    pub ruling: Option<(EntryNo, Option<OptionId>)>,
    pub open_objections: Vec<EntryNo>,
    pub facts_not_shown: usize,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Payload {
    Open(Roster),
    GivenOption,
    Join(Option<String>),
    Start(Start),
    Say(Act),
    Close(Close),
    Shown(Shown),
    Order(Order),
    Rule {
        choice: Option<OptionId>,
        lead: bool,
    },
    Stop {
        lead: bool,
    },
    Silent {
        lead: bool,
    },
    Result(ResultData),
}

#[derive(Clone, Eq, PartialEq)]
pub struct Saved {
    pub n: EntryNo,
    pub row: Row<Payload>,
    pub body: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApplyError {
    Number,
    Talk,
    Rules,
    Row,
    Time,
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The row does not fit this talk. Run hall verify.")
    }
}

impl std::error::Error for ApplyError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ActRef {
    pub first: EntryNo,
    pub rev: u32,
    pub len: u16,
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct Lap {
    pub place: Place,
    pub start: EntryNo,
    pub close: Option<EntryNo>,
    pub latest: BTreeMap<(SeatId, String), ActRef>,
    /// The entry that says that a seat gives no answer. An answer can still come after it.
    pub silent: BTreeMap<SeatId, EntryNo>,
}

#[derive(Clone, Default, Eq, PartialEq)]
pub(crate) struct Track {
    pub run: u32,
    pub used: Duration,
    pub run_used: Duration,
    pub laps: BTreeMap<(u16, u16), Arc<Lap>>,
    /// The close of each round. Keep it after a restart drops the round.
    pub closes: BTreeMap<Place, EntryNo>,
    /// The first discussion starts for all groups at once. Keep it across restarts.
    first_discussion: Option<EntryNo>,
    pub present: Option<(u16, u16)>,
    pub result: Option<EntryNo>,
    stopped: bool,
}

#[derive(Clone, Default, Eq, PartialEq)]
pub(crate) struct SeatLog {
    pub join: Option<EntryNo>,
    pub receipts: BTreeMap<(Place, String, u32), EntryNo>,
    pub shown: Vec<EntryNo>,
    pub rows: usize,
    pub bytes: usize,
}

#[derive(Clone, Eq, PartialEq)]
pub struct Talk {
    id: TalkId,
    format: Arc<Format>,
    rules: u32,
    len: usize,
    rows: Vec<Arc<Vec<Arc<Saved>>>>,
    pub(crate) tracks: BTreeMap<TrackId, Track>,
    pub(crate) open: Option<EntryNo>,
    pub(crate) given: Vec<EntryNo>,
    pub(crate) order: u32,
    pub(crate) orders: BTreeMap<u32, EntryNo>,
    pub(crate) in_force: BTreeMap<u32, EntryNo>,
    pub(crate) lead_restarts: BTreeSet<(TrackId, u16)>,
    pub(crate) seats: BTreeMap<SeatId, Arc<SeatLog>>,
    pub(crate) calls: BTreeMap<RequestId, EntryNo>,
}

impl Talk {
    pub fn new(id: TalkId, format: Format) -> Self {
        Self {
            id,
            format: Arc::new(format),
            rules: RULES,
            len: 0,
            rows: Vec::new(),
            tracks: BTreeMap::new(),
            open: None,
            given: Vec::new(),
            order: 0,
            orders: BTreeMap::new(),
            in_force: BTreeMap::new(),
            lead_restarts: BTreeSet::new(),
            seats: BTreeMap::new(),
            calls: BTreeMap::new(),
        }
    }

    /// An empty talk for saved rows. It keeps the rules number that the talk got when it began.
    pub fn saved(id: TalkId, format: Format, rules: u32) -> Result<Self, ApplyError> {
        if !(1..=RULES).contains(&rules) {
            return Err(ApplyError::Rules);
        }
        Ok(Self {
            rules,
            ..Self::new(id, format)
        })
    }

    pub fn id(&self) -> &TalkId {
        &self.id
    }
    pub fn format(&self) -> &Format {
        &self.format
    }
    pub fn rules(&self) -> u32 {
        self.rules
    }

    pub fn entries(&self) -> impl DoubleEndedIterator<Item = &Saved> {
        self.rows
            .iter()
            .flat_map(|chunk| chunk.iter().map(Arc::as_ref))
    }

    pub fn entry(&self, id: EntryNo) -> Option<&Saved> {
        let i = usize::try_from(id.get().checked_sub(1)?).ok()?;
        self.rows.get(i / CHUNK)?.get(i % CHUNK).map(Arc::as_ref)
    }

    pub fn roster(&self) -> Option<&Roster> {
        let Payload::Open(open) = &self.entry(self.open?)?.row.data.value else {
            return None;
        };
        Some(open)
    }

    /// The item that this seat defends.
    pub(crate) fn side(&self, seat: SeatId) -> Option<OptionId> {
        self.roster()?.sides.get(&seat).copied()
    }

    pub fn question(&self) -> Option<EntryNo> {
        self.open
    }

    /// The options supplied at open, in the given order.
    pub fn given_options(&self) -> Option<Vec<&str>> {
        self.given
            .iter()
            .map(|&id| self.entry(id)?.body.as_deref())
            .collect()
    }

    pub fn orders(&self) -> impl Iterator<Item = (u32, EntryNo)> + '_ {
        self.in_force.iter().map(|(&ord, &id)| (ord, id))
    }

    pub(crate) fn order_with_text(&self, body: &str) -> Option<(u32, EntryNo)> {
        self.orders().find(|&(_, id)| {
            self.entry(id)
                .is_some_and(|row| row.body.as_deref() == Some(body))
        })
    }

    pub fn current(&self, track: TrackId) -> Option<(Place, &Start)> {
        let lap = self.lap(track)?;
        Some((lap.place, self.start(lap)?))
    }

    pub fn result(&self, track: TrackId) -> Option<&ResultData> {
        let Payload::Result(result) = &self.entry(self.tracks.get(&track)?.result?)?.row.data.value
        else {
            return None;
        };
        Some(result)
    }

    pub fn time_used(&self, track: TrackId) -> Option<(Duration, Duration)> {
        let track = self.tracks.get(&track)?;
        Some((track.used, track.run_used))
    }

    pub fn newest_order(&self) -> u32 {
        self.order
    }

    pub fn last_shown_order(&self, seat: SeatId) -> Option<u32> {
        let n = *self.seats.get(&seat)?.shown.last()?;
        Some(self.entry(n)?.row.ord)
    }

    pub fn run(&self, track: TrackId) -> Option<u32> {
        self.tracks.get(&track).map(|t| t.run)
    }

    pub(crate) fn lap(&self, track: TrackId) -> Option<&Lap> {
        let track = self.tracks.get(&track)?;
        track.laps.get(&track.present?).map(Arc::as_ref)
    }

    pub(crate) fn start(&self, lap: &Lap) -> Option<&Start> {
        let Payload::Start(start) = &self.entry(lap.start)?.row.data.value else {
            return None;
        };
        Some(start)
    }

    pub(crate) fn closed(&self, lap: &Lap) -> Option<&Close> {
        let Payload::Close(close) = &self.entry(lap.close?)?.row.data.value else {
            return None;
        };
        Some(close)
    }

    /// The seat has a part in this round, and it has no answer and no silence yet.
    pub(crate) fn can_be_silent(&self, lap: &Lap, seat: SeatId) -> bool {
        self.start(lap)
            .is_some_and(|plan| plan.eligible.contains(&seat))
            && !lap.latest.contains_key(&(seat, SLOT.into()))
            && !lap.silent.contains_key(&seat)
    }

    /// The most rows that one seat can use. It is a rule for a new row, never for a saved one.
    pub(crate) fn seat_rows(&self) -> usize {
        MOST_SEAT_ROWS.min(ALL_SEAT_ROWS / self.seats.len().max(1))
    }

    /// Whether only the rows for a close and a stop are left.
    pub(crate) fn is_full(&self, more: usize) -> bool {
        self.len + more > MOST_ROWS as usize - LAST_ROWS
    }

    pub(crate) fn next_no(&self) -> Result<EntryNo, ApplyError> {
        u64::try_from(self.len)
            .ok()
            .and_then(|n| n.checked_add(1))
            .and_then(EntryNo::new)
            .ok_or(ApplyError::Number)
    }

    pub(crate) fn discussion_started(&self, track: TrackId) -> bool {
        self.tracks
            .get(&track)
            .is_some_and(|state| state.first_discussion.is_some())
    }

    /// The group of a late collect text sent after the discussion started.
    pub(crate) fn late_collect_group(&self, entry: &Saved) -> Option<u16> {
        let Action::Say {
            key,
            arrival: Arrival::Late,
            ..
        } = &entry.row.action
        else {
            return None;
        };
        let place = entry.row.place;
        let first = self.tracks.get(&place.track)?.first_discussion?;
        let roster = self.roster()?;
        (first < entry.n && roster.groups > 1 && definition(self, place)?.kind == StepKind::Collect)
            .then(|| roster.group(key.seat))
    }

    pub(crate) fn act_parts(&self, act: ActRef) -> impl Iterator<Item = &Saved> {
        (0..act.len).filter_map(move |i| {
            EntryNo::new(act.first.get() + u64::from(i)).and_then(|id| self.entry(id))
        })
    }
}

pub fn apply(
    talk: &mut Talk,
    entry: Entry<Payload>,
    body: Option<String>,
) -> Result<(), ApplyError> {
    if entry.hash.is_some() != body.is_some() {
        return Err(ApplyError::Row);
    }
    apply_saved(
        talk,
        Saved {
            n: entry.n,
            row: entry.row,
            body,
        },
    )
}

fn definition(talk: &Talk, place: Place) -> Option<&Step> {
    talk.format
        .steps()
        .get(usize::from(place.step.checked_sub(1)?))
}

fn check_start(talk: &Talk, place: Place, plan: &Start) -> Result<(), ApplyError> {
    let def = definition(talk, place).ok_or(ApplyError::Row)?;
    let roster = talk.roster().ok_or(ApplyError::Row)?;
    if !roster.has_defenders(&plan.options)
        || place.lap == 0
        || place.lap > talk.format.laps()
        || (place.lap > 1 && def.again.is_none())
        || plan
            .eligible
            .iter()
            .any(|seat| !talk.seats.contains_key(seat))
        || plan.holds.iter().any(|seat| !plan.eligible.contains(seat))
        || plan.more.len() + 1 != usize::from(roster.groups)
    {
        return Err(ApplyError::Row);
    }
    let key = (place.step, place.lap);
    match talk.tracks.get(&place.track) {
        Some(track) => {
            if place.run != track.run
                || track.laps.contains_key(&key)
                || track.stopped
                || talk
                    .result(place.track)
                    .is_some_and(|r| r.outcome.is_some())
                || talk.lap(place.track).is_some_and(|lap| lap.close.is_none())
            {
                return Err(ApplyError::Row);
            }
        }
        None if key == (1, 1) && place.run == 0 => {}
        None => return Err(ApplyError::Row),
    }
    Ok(())
}

fn check_say(
    talk: &Talk,
    entry: &Saved,
    key: &PartKey,
    arrival: Arrival,
) -> Result<Option<ActRef>, ApplyError> {
    let row = &entry.row;
    let place = row.place;
    let track = talk.tracks.get(&place.track).ok_or(ApplyError::Row)?;
    let step_lap = (place.step, place.lap);
    let lap = track
        .laps
        .get(&step_lap)
        .filter(|lap| lap.place == place)
        .ok_or(ApplyError::Row)?;
    if !talk
        .start(lap)
        .is_some_and(|plan| plan.eligible.contains(&key.seat))
    {
        return Err(ApplyError::Row);
    }
    let log = talk.seats.get(&key.seat).ok_or(ApplyError::Row)?;
    let first = log.receipts.get(&(place, key.slot.clone(), key.rev));
    if key.part == 0 {
        if first.is_some() {
            return Err(ApplyError::Row);
        }
    } else {
        let previous = entry
            .n
            .get()
            .checked_sub(1)
            .and_then(EntryNo::new)
            .and_then(|n| talk.entry(n));
        if first.and_then(|n| n.get().checked_add(u64::from(key.part))) != Some(entry.n.get())
            || !previous.is_some_and(|prev| {
                prev.row.place == place && prev.row.ord == row.ord && matches!(
                    &prev.row.action,
                    Action::Say { key: p, arrival: a, .. }
                    if *a == arrival && p.seat == key.seat && p.slot == key.slot && p.rev == key.rev
                        && p.part.checked_add(1) == Some(key.part)
                )
            })
        {
            return Err(ApplyError::Row);
        }
    }
    if arrival == Arrival::Late {
        if !lap
            .close
            .and_then(|n| talk.entry(n))
            .is_some_and(|close| close.row.used == row.used)
            || !matches!(row.data.value, Payload::Say(Act::Text { .. }))
            || definition(talk, place).is_none_or(|def| def.kind == StepKind::Vote)
        {
            return Err(ApplyError::Row);
        }
        return Ok(None);
    }
    if track.present != Some(step_lap)
        || lap.close.is_some()
        || track.stopped
        || talk
            .result(place.track)
            .is_some_and(|r| r.outcome.is_some())
    {
        return Err(ApplyError::Row);
    }
    let latest = lap.latest.get(&(key.seat, key.slot.clone()));
    let first = if key.part == 0 {
        if latest.is_some_and(|act| act.rev >= key.rev) {
            return Err(ApplyError::Row);
        }
        entry.n
    } else {
        latest
            .filter(|act| act.rev == key.rev && act.len == key.part)
            .ok_or(ApplyError::Row)?
            .first
    };
    let len = key.part.checked_add(1).ok_or(ApplyError::Row)?;
    Ok(Some(ActRef {
        first,
        rev: key.rev,
        len,
    }))
}

pub(crate) fn apply_saved(talk: &mut Talk, entry: Saved) -> Result<(), ApplyError> {
    use Action as A;
    use Payload as P;

    if entry.n != talk.next_no()? {
        return Err(ApplyError::Number);
    }
    let len = talk.len.checked_add(1).ok_or(ApplyError::Number)?;
    let row = &entry.row;
    if row.talk != talk.id {
        return Err(ApplyError::Talk);
    }
    if row.data.rules != talk.rules {
        return Err(ApplyError::Rules);
    }
    let id = row.place.track;
    let n = entry.n;
    if let Some(rid) = row.action.request_id()
        && talk.calls.contains_key(rid)
    {
        return Err(ApplyError::Row);
    }
    if !matches!(row.action, A::Open(_)) && talk.open.is_none() {
        return Err(ApplyError::Row);
    }
    let order = if matches!(row.action, A::Order(_)) {
        talk.order.checked_add(1).ok_or(ApplyError::Number)?
    } else {
        talk.order
    };
    if row.ord != order {
        return Err(ApplyError::Row);
    }
    let has_body = entry.body.is_some();
    let valid_body = match &row.data.value {
        P::Open(_) | P::GivenOption | P::Order(_) | P::Rule { .. } => has_body,
        P::Say(act) => has_body != matches!(act, Act::Pass),
        P::Stop { .. } => true,
        P::Start(_) | P::Join(_) | P::Close(_) | P::Shown(_) | P::Silent { .. } | P::Result(_) => {
            !has_body
        }
    };
    if !valid_body {
        return Err(ApplyError::Row);
    }
    let present = talk.lap(id).filter(|lap| lap.place == row.place);
    let active = present.is_some_and(|lap| lap.close.is_none())
        && !talk.tracks.get(&id).is_some_and(|track| track.stopped)
        && talk.result(id).is_none_or(|r| r.outcome.is_none());
    let time = if matches!(row.data.value, P::Open(_) | P::Start(_)) {
        if !row.used.is_zero() {
            return Err(ApplyError::Time);
        }
        None
    } else {
        let track = talk.tracks.get(&id).ok_or(ApplyError::Row)?;
        let historical = matches!(
            row.action,
            A::Say {
                arrival: Arrival::Late,
                ..
            }
        );
        if historical {
            None
        } else {
            let delta = row.used.checked_sub(track.used).ok_or(ApplyError::Time)?;
            Some(track.run_used.checked_add(delta).ok_or(ApplyError::Time)?)
        }
    };
    match (&row.action, &row.data.value) {
        (A::Open(_), P::Open(roster)) if talk.open.is_none() => {
            let (low, high) = talk.format.seat_range();
            let count = u16::try_from(roster.seats.len()).map_err(|_| ApplyError::Row)?;
            if (row.place.run, row.place.step, row.place.lap) != (0, 1, 1)
                || !(low..=high).contains(&count)
                || !(1..=MOST_WIDTH).contains(&roster.width)
                || !(1..=MOST_GROUPS).contains(&roster.groups)
                || roster.seats.iter().collect::<BTreeSet<_>>().len() != usize::from(count)
                || !roster.sides_fit(&talk.format)
                || roster.format_sum
                    != crate::integrity::format_sum(talk.format.source().as_bytes())
            {
                return Err(ApplyError::Row);
            }
            talk.open = Some(n);
            talk.tracks.insert(id, Track::default());
            talk.seats.extend(
                roster
                    .seats
                    .iter()
                    .map(|&seat| (seat, Arc::new(SeatLog::default()))),
            );
        }
        (A::Record { kind }, P::GivenOption)
            if talk.format.item() == Some(kind)
                && talk.lap(id).is_none()
                && talk.open.and_then(|n| talk.entry(n)).is_some_and(|open| {
                    open.row.place == row.place && open.row.door == row.door
                }) =>
        {
            talk.given.push(n);
        }
        (A::Join(seat), P::Join(_)) if active => {
            let log = talk.seats.get_mut(seat).ok_or(ApplyError::Row)?;
            if log.join.is_some() {
                return Err(ApplyError::Row);
            }
            let log = Arc::make_mut(log);
            log.join = Some(n);
            log.rows += 1;
        }
        (A::Record { kind }, P::Start(plan)) if kind == "start" => {
            check_start(talk, row.place, plan)?;
            let key = (row.place.step, row.place.lap);
            let discusses =
                definition(talk, row.place).is_some_and(|def| def.kind == StepKind::Discuss);
            let track = talk.tracks.entry(id).or_default();
            if discusses {
                track.first_discussion.get_or_insert(n);
            }
            track.laps.insert(
                key,
                Arc::new(Lap {
                    place: row.place,
                    start: n,
                    close: None,
                    latest: BTreeMap::new(),
                    silent: BTreeMap::new(),
                }),
            );
            track.present = Some(key);
            track.used = Duration::ZERO;
        }
        (A::Say { key, arrival, .. }, P::Say(_)) => {
            let act = check_say(talk, &entry, key, *arrival)?;
            let log = talk.seats.get_mut(&key.seat).ok_or(ApplyError::Row)?;
            let bytes = log
                .bytes
                .checked_add(entry.body.as_ref().map_or(0, String::len))
                .ok_or(ApplyError::Number)?;
            if let Some(act) = act {
                let lap = talk
                    .tracks
                    .get_mut(&id)
                    .and_then(|track| track.laps.get_mut(&(row.place.step, row.place.lap)))
                    .ok_or(ApplyError::Row)?;
                Arc::make_mut(lap)
                    .latest
                    .insert((key.seat, key.slot.clone()), act);
            }
            let log = Arc::make_mut(log);
            if key.part == 0 {
                log.receipts
                    .insert((row.place, key.slot.clone(), key.rev), n);
            }
            log.rows += 1;
            log.bytes = bytes;
        }
        (A::Close, P::Close(_)) if active => {
            let track = talk.tracks.get_mut(&id).ok_or(ApplyError::Row)?;
            let lap = track
                .laps
                .get_mut(&(row.place.step, row.place.lap))
                .ok_or(ApplyError::Row)?;
            Arc::make_mut(lap).close = Some(n);
            track.closes.insert(row.place, n);
        }
        (A::Shown(seat), P::Shown(_)) if present.is_some() => {
            let log = Arc::make_mut(talk.seats.get_mut(seat).ok_or(ApplyError::Row)?);
            log.shown.push(n);
            log.rows += 1;
        }
        (A::Order(_), P::Order(order)) if present.is_some() => {
            if order
                .retired
                .is_some_and(|o| !talk.in_force.contains_key(&o))
            {
                return Err(ApplyError::Row);
            }
            let same = entry
                .body
                .as_deref()
                .and_then(|body| talk.order_with_text(body));
            if let Some(step) = order.restart {
                let track = talk.tracks.get_mut(&id).ok_or(ApplyError::Row)?;
                if !track.laps.contains_key(&(step, 1)) || track.stopped {
                    return Err(ApplyError::Row);
                }
                track.laps.retain(|&(s, _), _| s < step);
                track.run = row.ord;
                track.result = None;
                track.present = None;
                track.run_used = Duration::ZERO;
                track.used = Duration::ZERO;
                if order.lead {
                    talk.lead_restarts.insert((id, step));
                }
            }
            // A new order can change what a silent seat says, so each seat is asked again.
            if let Some(track) = talk.tracks.get_mut(&id)
                && let Some(key) = track.present
                && let Some(lap) = track.laps.get_mut(&key)
                && !lap.silent.is_empty()
            {
                Arc::make_mut(lap).silent.clear();
            }
            talk.order = row.ord;
            if let Some(old) = order.retired {
                talk.in_force.remove(&old);
            }
            if same.is_none_or(|(ord, _)| Some(ord) == order.retired) {
                talk.in_force.insert(row.ord, n);
            }
            talk.orders.insert(row.ord, n);
        }
        (A::Rule(_), P::Rule { choice, .. })
            if active
                && definition(talk, row.place).is_some_and(Step::is_ruling)
                && talk.roster().is_some_and(|roster| roster.ruling)
                && choice.is_none_or(|choice| {
                    present.and_then(|lap| talk.start(lap)).is_some_and(|plan| {
                        plan.options.iter().any(|option| option.label == choice)
                    })
                }) => {}
        (A::Stop(_), P::Stop { .. }) if active => {
            talk.tracks.get_mut(&id).ok_or(ApplyError::Row)?.stopped = true;
        }
        (A::Silent(seat), P::Silent { .. })
            if active && present.is_some_and(|lap| talk.can_be_silent(lap, *seat)) =>
        {
            let lap = talk
                .tracks
                .get_mut(&id)
                .and_then(|track| track.laps.get_mut(&(row.place.step, row.place.lap)))
                .ok_or(ApplyError::Row)?;
            Arc::make_mut(lap).silent.insert(*seat, n);
        }
        (A::Record { kind }, P::Result(_)) if kind == "result" && present.is_some() => {
            talk.tracks.get_mut(&id).ok_or(ApplyError::Row)?.result = Some(n);
        }
        _ => return Err(ApplyError::Row),
    }
    if let Some(run_used) = time
        && !matches!(
            row.data.value,
            P::Order(Order {
                restart: Some(_),
                ..
            })
        )
        && let Some(track) = talk.tracks.get_mut(&id)
    {
        track.used = row.used;
        track.run_used = run_used;
    }
    if let Some(rid) = row.action.request_id() {
        talk.calls.insert(rid.clone(), n);
    }
    let entry = Arc::new(entry);
    if let Some(tail) = talk.rows.last_mut().filter(|tail| tail.len() < CHUNK) {
        Arc::make_mut(tail).push(entry);
    } else {
        let mut tail = Vec::with_capacity(CHUNK);
        tail.push(entry);
        talk.rows.push(Arc::new(tail));
    }
    talk.len = len;
    Ok(())
}

pub(crate) fn record(kind: &str) -> Action {
    Action::Record { kind: kind.into() }
}

impl Saved {
    pub fn is_ballot(&self) -> bool {
        matches!(&self.row.data.value, Payload::Say(act) if act.is_ballot())
    }

    pub fn author(&self) -> crate::entry::Author {
        use crate::entry::Author;
        match (&self.row.action, &self.row.data.value) {
            (Action::Say { key, .. }, _) => Author::Seat(key.seat),
            (Action::Join(seat) | Action::Shown(seat), _) => Author::Seat(*seat),
            (
                _,
                Payload::Order(Order { lead: true, .. })
                | Payload::Rule { lead: true, .. }
                | Payload::Stop { lead: true }
                | Payload::Silent { lead: true },
            ) => Author::Lead,
            (_, Payload::Open(_) | Payload::GivenOption)
                if matches!(self.row.door, Door::Cli | Door::Relay) =>
            {
                Author::Lead
            }
            _ => Author::Person,
        }
    }
}
