//! Row keys and the data that the store saves with them.

use std::fmt;
use std::num::{NonZeroU16, NonZeroU64};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct EntryNo(NonZeroU64);

impl EntryNo {
    pub fn new(n: u64) -> Option<Self> {
        NonZeroU64::new(n).map(Self)
    }

    pub fn get(self) -> u64 {
        self.0.get()
    }
}

impl fmt::Display for EntryNo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "e{}", self.get())
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct SeatId(NonZeroU16);

impl SeatId {
    pub fn new(n: u16) -> Option<Self> {
        NonZeroU16::new(n).map(Self)
    }

    pub fn get(self) -> u16 {
        self.0.get()
    }
}

impl fmt::Display for SeatId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "s{}", self.get())
    }
}

#[derive(
    Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize,
)]
pub struct TrackId {
    pub panel: u16,
    pub grp: u16,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Place {
    pub run: u32,
    pub step: u16,
    pub lap: u16,
    pub track: TrackId,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ActKey {
    pub place: Place,
    pub part_key: PartKey,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct PartKey {
    pub seat: SeatId,
    pub slot: String,
    pub rev: u32,
    pub part: u16,
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TalkId(String);

impl TalkId {
    pub fn parse(id: &str) -> Option<Self> {
        let suffix = id.strip_prefix('t')?;
        (!suffix.is_empty()
            && suffix
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()))
        .then(|| Self(id.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct RequestId(String);

impl RequestId {
    pub fn new(value: String) -> Option<Self> {
        (!value.is_empty()).then_some(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Author {
    Person,
    Lead,
    Seat(SeatId),
}

impl fmt::Display for Author {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Person => f.write_str("person"),
            Self::Lead => f.write_str("lead"),
            Self::Seat(seat) => seat.fmt(f),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Door {
    Terminal,
    Cli,
    Relay,
    Engine,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Arrival {
    OnTime,
    Late,
}

// A row only carries the unique key for its action.
#[derive(Clone, Eq, PartialEq)]
pub enum Action {
    Open(RequestId),
    Join(SeatId),
    Shown(SeatId),
    Say {
        key: PartKey,
        kind: String,
        arrival: Arrival,
    },
    Close,
    Order(RequestId),
    Rule(RequestId),
    Stop(RequestId),
    /// This seat gives no answer in this round. The lead or a person says it.
    Silent(SeatId),
    Record {
        kind: String,
    },
}

impl Action {
    pub fn request_id(&self) -> Option<&RequestId> {
        match self {
            Self::Open(id) | Self::Order(id) | Self::Rule(id) | Self::Stop(id) => Some(id),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Data<T> {
    pub rules: u32,
    pub value: T,
}

#[derive(Clone, Eq, PartialEq)]
pub struct Row<T> {
    pub talk: TalkId,
    pub place: Place,
    pub ord: u32,
    pub at: i64,
    pub used: std::time::Duration,
    pub door: Door,
    pub action: Action,
    pub data: Data<T>,
}

impl<T> Row<T> {
    pub fn act_key(&self) -> Option<(&TalkId, ActKey)> {
        let Action::Say { key, .. } = &self.action else {
            return None;
        };
        Some((
            &self.talk,
            ActKey {
                place: self.place,
                part_key: key.clone(),
            },
        ))
    }

    pub fn close_key(&self) -> Option<(&TalkId, Place)> {
        matches!(self.action, Action::Close).then_some((&self.talk, self.place))
    }
}

// The store sets the number and hashes only after the engine makes a draft.
pub struct Draft<T> {
    pub row: Row<T>,
    pub body: Option<String>,
}

pub struct Entry<T> {
    pub row: Row<T>,
    pub n: EntryNo,
    pub hash: Option<[u8; 32]>,
    pub sum: [u8; 32],
}

// Keep body bytes out of rows that a view can inspect before release.
pub struct Body {
    pub talk: TalkId,
    pub n: EntryNo,
    pub salt: [u8; 32],
    pub text: String,
}

pub struct FormatRow {
    pub sum: [u8; 32],
    pub bytes: Vec<u8>,
}

pub struct TalkRow {
    pub id: TalkId,
    pub format_sum: [u8; 32],
    pub rules: u32,
    pub key: [u8; 32],
    pub ended: bool,
}
