//! A test can hold the writer at a commit stage and observe waits.

use std::os::unix::net::UnixDatagram;
use std::sync::OnceLock;
use std::time::Duration;

use crate::host::{Error, Home};
use crate::writer::{CommitStage, Hooks};

static SINK: OnceLock<UnixDatagram> = OnceLock::new();
const TIME: Duration = Duration::from_secs(3);

pub fn configure(home: &Home) -> Result<Hooks, Error> {
    let Some(sink) = std::env::var_os("HALL_TEST_EVENTS") else {
        return Ok(Hooks::default());
    };
    let fail = || Error::Start("The test event socket is not available.".into());
    let events = UnixDatagram::unbound().map_err(|_| fail())?;
    events.set_nonblocking(true).map_err(|_| fail())?;
    events.connect(&sink).map_err(|_| fail())?;
    SINK.set(events).map_err(|_| fail())?;
    let Ok(hold) = std::env::var("HALL_TEST_HOLD") else {
        return Ok(Hooks::default());
    };
    let stage = match hold.as_str() {
        "" | "short_wait" => return Ok(Hooks::default()),
        "before_commit" => CommitStage::BeforeCommit,
        "after_commit" => CommitStage::AfterCommit,
        "before_answer" => CommitStage::BeforeAnswer,
        _ => return Err(fail()),
    };
    let gate = UnixDatagram::bind(home.dir().join(".test-writer")).map_err(|_| fail())?;
    gate.connect(sink).map_err(|_| fail())?;
    gate.set_read_timeout(Some(TIME)).map_err(|_| fail())?;
    gate.set_write_timeout(Some(TIME)).map_err(|_| fail())?;
    Ok(Hooks {
        commit: Some(Box::new(move |at| {
            if at != stage {
                return false;
            }
            let mut command = [0];
            gate.send(hold.as_bytes()).is_err()
                || gate.recv(&mut command).is_err()
                || command != *b"c"
        })),
    })
}

pub fn event(name: &str) {
    if let Some(sink) = SINK.get() {
        drop(sink.send(name.as_bytes()));
    }
}

pub fn wait_time(limit: Duration) -> Duration {
    if SINK.get().is_some()
        && std::env::var("HALL_TEST_HOLD").is_ok_and(|value| value == "short_wait")
    {
        return limit.min(Duration::from_millis(50));
    }
    limit
}
