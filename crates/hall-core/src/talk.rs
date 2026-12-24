//! The state rebuilt from saved rows.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::count::Tally;
use crate::entry::{
    Action, Arrival, Door, Entry, EntryNo, Place, RequestId, Row, SeatId, TalkId, TrackId,
};
use crate::format::Format;
use crate::text::OptionId;

pub const RULES: u32 = 1;
pub const MAIN: TrackId = TrackId { panel: 0, grp: 0 };
pub const SLOT: &str = "";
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

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Roster {
    pub seats: Vec<SeatId>,
    pub width: u16,
    pub ruling: bool,
    pub stay: bool,
    pub run_limit: Duration,
    pub format_sum: [u8; 32],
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
    },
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
    Rule(Option<OptionId>),
    Stop,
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
}

#[derive(Clone, Default, Eq, PartialEq)]
pub(crate) struct Track {
    pub run: u32,
    pub used: Duration,
    pub run_used: Duration,
    pub laps: BTreeMap<(u16, u16), Arc<Lap>>,
    pub present: Option<(u16, u16)>,
    pub result: Option<EntryNo>,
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

    pub fn id(&self) -> &TalkId {
        &self.id
    }
    pub fn format(&self) -> &Format {
        &self.format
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

    pub fn question(&self) -> Option<EntryNo> {
        self.open
    }

    pub fn orders(&self) -> impl Iterator<Item = (u32, EntryNo)> + '_ {
        self.in_force.iter().map(|(&ord, &id)| (ord, id))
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

    pub(crate) fn next_no(&self) -> Result<EntryNo, ApplyError> {
        u64::try_from(self.len)
            .ok()
            .and_then(|n| n.checked_add(1))
            .and_then(EntryNo::new)
            .ok_or(ApplyError::Number)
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

pub(crate) fn apply_saved(talk: &mut Talk, entry: Saved) -> Result<(), ApplyError> {
    use Action as A;
    use Payload as P;

    if entry.n != talk.next_no()? {
        return Err(ApplyError::Number);
    }
    let row = &entry.row;
    if row.talk != talk.id {
        return Err(ApplyError::Talk);
    }
    if row.data.rules != RULES {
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
    if let Some(seat) = match &row.action {
        A::Join(seat) | A::Shown(seat) => Some(*seat),
        A::Say { key, .. } => Some(key.seat),
        _ => None,
    } && !talk.seats.contains_key(&seat)
    {
        return Err(ApplyError::Row);
    }
    match (&row.action, &row.data.value) {
        (A::Open(_), P::Open(roster))
            if talk.open.is_none()
                && entry.body.is_some()
                && roster.format_sum
                    == *blake3::hash(talk.format.source().as_bytes()).as_bytes() =>
        {
            talk.open = Some(n);
            talk.tracks.insert(id, Track::default());
            talk.seats.extend(
                roster
                    .seats
                    .iter()
                    .map(|&seat| (seat, Arc::new(SeatLog::default()))),
            );
        }
        (A::Record { .. }, P::GivenOption) if entry.body.is_some() => talk.given.push(n),
        (A::Join(seat), P::Join(_)) => {
            let log = Arc::make_mut(talk.seats.get_mut(seat).ok_or(ApplyError::Row)?);
            if log.join.is_some() {
                return Err(ApplyError::Row);
            }
            log.join = Some(n);
            log.rows += 1;
        }
        (A::Record { .. }, P::Start(_)) => {
            use std::collections::btree_map::Entry;

            let key = (row.place.step, row.place.lap);
            let track = match talk.tracks.entry(id) {
                Entry::Occupied(track) => track.into_mut(),
                Entry::Vacant(track) if key == (1, 1) && row.place.run == 0 => {
                    track.insert(Track::default())
                }
                Entry::Vacant(_) => return Err(ApplyError::Row),
            };
            if track.laps.contains_key(&key) || row.place.run != track.run {
                return Err(ApplyError::Row);
            }
            track.laps.insert(
                key,
                Arc::new(Lap {
                    place: row.place,
                    start: n,
                    close: None,
                    latest: BTreeMap::new(),
                }),
            );
            track.present = Some(key);
            track.used = Duration::ZERO;
        }
        (A::Say { key, arrival, .. }, P::Say(act)) => {
            if entry.body.is_some() == matches!(act, Act::Pass) {
                return Err(ApplyError::Row);
            }
            let log = Arc::make_mut(talk.seats.get_mut(&key.seat).ok_or(ApplyError::Row)?);
            let receipt = (row.place, key.slot.clone(), key.rev);
            if key.part == 0 && log.receipts.contains_key(&receipt) {
                return Err(ApplyError::Row);
            }
            if *arrival == Arrival::OnTime {
                let track = talk.tracks.get_mut(&id).ok_or(ApplyError::Row)?;
                let lap = track
                    .present
                    .and_then(|key| track.laps.get_mut(&key))
                    .map(Arc::make_mut)
                    .ok_or(ApplyError::Row)?;
                if lap.place != row.place || lap.close.is_some() {
                    return Err(ApplyError::Row);
                }
                let slot = (key.seat, key.slot.clone());
                if key.part == 0 {
                    if lap.latest.get(&slot).is_some_and(|act| act.rev >= key.rev) {
                        return Err(ApplyError::Row);
                    }
                    lap.latest.insert(
                        slot,
                        ActRef {
                            first: n,
                            rev: key.rev,
                            len: 1,
                        },
                    );
                } else {
                    let act = lap.latest.get_mut(&slot).ok_or(ApplyError::Row)?;
                    if act.rev != key.rev
                        || act.len != key.part
                        || act.first.get().checked_add(u64::from(key.part)) != Some(n.get())
                    {
                        return Err(ApplyError::Row);
                    }
                    act.len = act.len.checked_add(1).ok_or(ApplyError::Row)?;
                }
            } else if key.part > 0 {
                let first = log.receipts.get(&receipt).ok_or(ApplyError::Row)?;
                if first.get().checked_add(u64::from(key.part)) != Some(n.get()) {
                    return Err(ApplyError::Row);
                }
            }
            if key.part == 0 {
                log.receipts.insert(receipt, n);
            }
            log.rows += 1;
            log.bytes += entry.body.as_ref().map_or(0, String::len);
        }
        (A::Close, P::Close(_)) => {
            let track = talk.tracks.get_mut(&id).ok_or(ApplyError::Row)?;
            let lap = track
                .present
                .and_then(|key| track.laps.get_mut(&key))
                .map(Arc::make_mut)
                .ok_or(ApplyError::Row)?;
            if lap.place != row.place || lap.close.is_some() {
                return Err(ApplyError::Row);
            }
            lap.close = Some(n);
        }
        (A::Shown(seat), P::Shown(_)) => {
            let log = Arc::make_mut(talk.seats.get_mut(seat).ok_or(ApplyError::Row)?);
            log.shown.push(n);
            log.rows += 1;
        }
        (A::Order(_), P::Order(order)) => {
            if entry.body.is_none()
                || talk.order.checked_add(1) != Some(row.ord)
                || order
                    .retired
                    .is_some_and(|o| !talk.in_force.contains_key(&o))
            {
                return Err(ApplyError::Row);
            }
            if let Some(step) = order.restart {
                let track = talk.tracks.get_mut(&id).ok_or(ApplyError::Row)?;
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
            talk.order = row.ord;
            if let Some(old) = order.retired {
                talk.in_force.remove(&old);
            }
            talk.in_force.insert(row.ord, n);
            talk.orders.insert(row.ord, n);
        }
        (A::Rule(_), P::Rule(_)) | (A::Stop(_), P::Stop) => {}
        (A::Record { .. }, P::Result(_)) => {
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
    {
        let track = talk.tracks.get_mut(&id).ok_or(ApplyError::Row)?;
        track.used = row.used;
        track.run_used = run_used;
    }
    if let Some(rid) = row.action.request_id() {
        talk.calls.insert(rid.clone(), n);
    }
    if talk.len.is_multiple_of(CHUNK) {
        talk.rows.push(Arc::new(Vec::with_capacity(CHUNK)));
    }
    let tail = talk.rows.last_mut().ok_or(ApplyError::Number)?;
    Arc::make_mut(tail).push(Arc::new(entry));
    talk.len += 1;
    Ok(())
}

pub(crate) fn record(kind: &str) -> Action {
    Action::Record { kind: kind.into() }
}

impl Saved {
    pub fn author(&self) -> crate::entry::Author {
        use crate::entry::Author;
        match &self.row.action {
            Action::Say { key, .. } => Author::Seat(key.seat),
            Action::Join(seat) | Action::Shown(seat) => Author::Seat(*seat),
            Action::Order(_) | Action::Rule(_) | Action::Stop(_)
                if self.row.door != Door::Terminal =>
            {
                Author::Lead
            }
            _ => Author::Person,
        }
    }
}
