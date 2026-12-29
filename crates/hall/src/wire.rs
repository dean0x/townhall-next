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
const WHY_CAP: usize = 16 * LINE_CAP;
pub const BAD_WORD: &str =
    "Invalid seat or lead word. Check the word and run the same command again.";
pub const INCOMPATIBLE: &str = "Another version of hall still runs in the background. It ends one minute after its last work.\n\
     An open question is work too. Wait, then run the same command again.\n\
     Or run hall serve --stop in your own terminal. It saves each open question, and you can go on with it later.";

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
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        person: bool,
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
        self.read_limited(LINE_CAP).await
    }

    pub async fn response(&mut self, command: &Command) -> Result<Option<Response>, Error> {
        let cap = if matches!(command, Command::Why { .. }) {
            WHY_CAP
        } else {
            LINE_CAP
        };
        self.read_limited(cap).await
    }

    async fn read_limited<T: DeserializeOwned>(&mut self, cap: usize) -> Result<Option<T>, Error> {
        for _ in 0..=cap {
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
            if self.partial.len() + n > cap {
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
    encode_limited(value, LINE_CAP)
}

pub fn encode_why(response: &Response) -> Result<Vec<u8>, Error> {
    encode_limited(response, WHY_CAP)
}

fn encode_limited(value: &impl Serialize, cap: usize) -> Result<Vec<u8>, Error> {
    let mut line = LineWriter {
        bytes: Vec::with_capacity(128),
        cap,
        too_long: false,
    };
    let encoded = serde_json::to_writer(&mut line, value);
    if line.too_long {
        return Err(Error::Size);
    }
    encoded.map_err(|_| Error::Frame)?;
    line.bytes.push(b'\n');
    Ok(line.bytes)
}

struct LineWriter {
    bytes: Vec<u8>,
    cap: usize,
    too_long: bool,
}

impl io::Write for LineWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.cap - self.bytes.len() {
            self.too_long = true;
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let end = self.bytes.len() + bytes.len();
        if end + 1 > self.bytes.capacity() {
            let capacity = (2 * self.bytes.capacity()).max(end + 1).min(self.cap + 1);
            self.bytes.reserve_exact(capacity - self.bytes.len());
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub async fn write(
    output: &mut (impl AsyncWrite + Unpin),
    value: &impl Serialize,
) -> Result<(), Error> {
    output.write_all(&encode(value)?).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use serde::ser::SerializeSeq;

    use super::*;

    #[tokio::test]
    async fn only_the_why_client_accepts_a_larger_response() {
        for (command, cap) in [
            (Command::Serve {}, 1_048_576),
            (
                Command::Why {
                    talk: "tabcd".into(),
                    entry: None,
                },
                16_777_216,
            ),
        ] {
            for extra in [0, 1] {
                let payload = "x".repeat(cap - 20 + extra);
                let frame = format!("{{\"exit\":0,\"text\":\"{payload}\"}}\n");
                let mut lines = Lines::new(frame.as_bytes());
                let response = lines.response(&command).await;
                if extra == 0 {
                    assert!(matches!(response, Ok(Some(reply)) if reply.text.len() == cap - 20));
                } else {
                    assert!(matches!(response, Err(Error::Size)));
                }
            }
        }
    }

    #[test]
    fn the_encoder_stops_before_the_rest_of_a_long_value() {
        struct Long<'a>(&'a Cell<usize>);

        impl Serialize for Long<'_> {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let mut sequence = serializer.serialize_seq(Some(64))?;
                let chunk = "x".repeat(32_768);
                for n in 1..=64 {
                    self.0.set(n);
                    sequence.serialize_element(&chunk)?;
                }
                sequence.end()
            }
        }

        let chunks = Cell::new(0);
        assert!(matches!(encode(&Long(&chunks)), Err(Error::Size)));
        assert_eq!(chunks.get(), 32);
    }
}
