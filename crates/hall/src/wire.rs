//! Bounded lines on the local socket. Only the wire types cross it.

use std::io;

use hall_core::entry::{Door, EntryNo, SeatId};
use hall_core::text::{Join, OptionId};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use thiserror::Error;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

pub const PROTOCOL: u32 = 3;
pub const LINE_CAP: usize = 1024 * 1024;
pub const INCOMPATIBLE: &str =
    "The hall uses a different protocol. Run hall serve --stop. Then run the same command again.";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    pub protocol: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop: Option<StopHello>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StopHello {
    pub door: Source,
}

#[derive(Deserialize)]
pub struct StopReply {
    pub exit: u8,
    pub text: String,
}

#[derive(Deserialize, Serialize)]
pub struct Greeting {
    pub protocol: u32,
    pub version: String,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Agent,
    Terminal,
    Relay,
}

impl From<Source> for Door {
    fn from(value: Source) -> Self {
        match value {
            Source::Agent => Self::Cli,
            Source::Terminal => Self::Terminal,
            Source::Relay => Self::Relay,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub door: Source,
    pub call: Command,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Serve {},
    ServeStop {},
    Open {
        id: String,
        /// The name of a built-in format, never its text or a path.
        format: String,
        question: String,
        #[serde(default)]
        options: Vec<String>,
        seats: u16,
        /// The number of agents at a time. Without it the process takes one that fits the seats.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u16>,
        /// The number of blind groups. Without it the talk has one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        groups: Option<u16>,
        #[serde(default)]
        ruling: bool,
        #[serde(default)]
        stay: bool,
        #[serde(default)]
        again: bool,
        #[serde(default)]
        families: Vec<(String, u16)>,
    },
    Join {
        word: String,
        family: Option<String>,
    },
    Next {
        word: String,
        #[serde(default)]
        wait: bool,
    },
    Read {
        word: String,
        item: ReadItem,
    },
    Say {
        code: String,
        #[serde(default)]
        head: Vec<String>,
        body: String,
    },
    Order {
        talk: String,
        id: String,
        text: String,
        from: Option<String>,
        retire: Option<u32>,
        lead: Option<String>,
    },
    Rule {
        talk: String,
        id: String,
        run: u32,
        choice: Option<OptionId>,
        #[serde(default)]
        reason: String,
        lead: Option<String>,
    },
    Stop {
        talk: String,
        id: String,
        reason: Option<String>,
        lead: Option<String>,
    },
    Silent {
        talk: String,
        seat: SeatId,
        at: Option<At>,
        lead: Option<String>,
    },
    Run {
        talk: String,
        lead: Option<String>,
    },
    Due {
        talk: String,
        #[serde(default)]
        json: bool,
        #[serde(default)]
        words: bool,
        lead: Option<String>,
    },
    Watch {
        talk: Option<String>,
        #[serde(default)]
        follow: bool,
    },
    Result {
        talk: String,
        #[serde(default)]
        json: bool,
        #[serde(default)]
        details: bool,
        /// The options that the reader takes as one, only as letters.
        #[serde(default)]
        same: Vec<Join>,
    },
    Why {
        talk: String,
        entry: Option<EntryNo>,
    },
    Verify {
        talk: Option<String>,
    },
}

/// The round and the newest order, as `due` shows them.
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct At {
    pub run: u32,
    pub step: u16,
    pub lap: u16,
    pub order: u32,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ReadItem {
    Page(u16),
    Entry(EntryNo),
}

impl Command {
    pub fn priority(&self) -> bool {
        matches!(
            self,
            Self::Stop { .. } | Self::Order { .. } | Self::Run { .. }
        )
    }

    pub fn may_start(&self) -> bool {
        !matches!(
            self,
            Self::Join { .. }
                | Self::Next { .. }
                | Self::Read { .. }
                | Self::Say { .. }
                | Self::ServeStop {}
        )
    }

    pub fn is_read(&self) -> bool {
        matches!(
            self,
            Self::Next { .. }
                | Self::Read { .. }
                | Self::Due { .. }
                | Self::Watch { .. }
                | Self::Result { .. }
                | Self::Why { .. }
                | Self::Verify { .. }
        )
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    pub exit: u8,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    Seat,
    Talk,
}

impl Response {
    pub fn with_limit(mut self, limit: Limit) -> Self {
        let name = match limit {
            Limit::Seat => "seat",
            Limit::Talk => "talk",
        };
        self.data = Some(serde_json::json!({"limit": name}));
        self
    }

    pub fn limit(&self) -> Option<Limit> {
        if self.exit != 5 {
            return None;
        }
        match self.data.as_ref()?.get("limit")?.as_str()? {
            "seat" => Some(Limit::Seat),
            "talk" => Some(Limit::Talk),
            _ => None,
        }
    }

    pub fn text(exit: u8, text: impl Into<String>) -> Self {
        Self {
            exit,
            text: text.into(),
            data: None,
            more: false,
        }
    }
}

#[derive(Debug, Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("Invalid request line. Run hall watch.")]
    Frame,
    #[error("Request line too long. Run hall watch.")]
    Size,
}

/// Keep a partial line if a select branch cancels the read.
pub struct Lines<R> {
    input: R,
    partial: Vec<u8>,
}

impl<R: AsyncBufRead + Unpin> Lines<R> {
    pub fn new(input: R) -> Self {
        Self {
            input,
            partial: Vec::new(),
        }
    }

    pub async fn read<T: DeserializeOwned>(&mut self) -> Result<Option<T>, Error> {
        for _ in 0..=LINE_CAP {
            let chunk = self.input.fill_buf().await?;
            if chunk.is_empty() {
                return if self.partial.is_empty() {
                    Ok(None)
                } else {
                    Err(Error::Frame)
                };
            }
            let end = chunk.iter().position(|&byte| byte == b'\n');
            let n = end.unwrap_or(chunk.len());
            if self.partial.len() + n > LINE_CAP {
                return Err(Error::Size);
            }
            self.partial.extend_from_slice(&chunk[..n]);
            self.input.consume(n + usize::from(end.is_some()));
            if end.is_some() {
                let value = serde_json::from_slice(&self.partial).map_err(|_| Error::Frame);
                self.partial.clear();
                return value.map(Some);
            }
        }
        Err(Error::Size)
    }

    /// A waiting call does not allow another call on its connection.
    pub async fn interrupted(&mut self) {
        drop(self.input.fill_buf().await);
    }
}

pub fn is_user(socket: &tokio::net::UnixStream, owner: u32) -> io::Result<bool> {
    Ok(socket.peer_cred()?.uid() == owner)
}

pub fn encode(value: &impl Serialize) -> Result<Vec<u8>, Error> {
    let mut bytes = serde_json::to_vec(value).map_err(|_| Error::Frame)?;
    if bytes.len() > LINE_CAP {
        return Err(Error::Size);
    }
    bytes.push(b'\n');
    Ok(bytes)
}

pub async fn write(
    output: &mut (impl AsyncWrite + Unpin),
    value: &impl Serialize,
) -> Result<(), Error> {
    output.write_all(&encode(value)?).await?;
    Ok(())
}
