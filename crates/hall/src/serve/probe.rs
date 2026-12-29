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
        ""
        | "short_idle"
        | "short_wait"
        | "reserve_one"
        | "file_table"
        | "before_replay"
        | "before_socket_close" => {
            return Ok(Hooks::default());
        }
        "before_commit" => CommitStage::BeforeCommit,
        "after_commit" => CommitStage::AfterCommit,
        "before_answer" => CommitStage::BeforeAnswer,
        _ => return Err(fail()),
    };
    let gate = gate(home, &sink).map_err(|_| fail())?;
    Ok(Hooks {
        commit: Some(Box::new(move |at| {
            if at != stage {
                return false;
            }
            !hold_at(&gate, &hold)
        })),
    })
}

pub fn before_replay(home: &Home) -> Result<(), Error> {
    const HOLD: &str = "before_replay";
    let Some(sink) = std::env::var_os("HALL_TEST_EVENTS").filter(|_| enabled(HOLD)) else {
        return Ok(());
    };
    if gate(home, &sink).is_ok_and(|gate| hold_at(&gate, HOLD)) {
        return Ok(());
    }
    Err(Error::Start("The test did not release the replay.".into()))
}

const SOCKET_CLOSE: &str = "before_socket_close";

pub fn socket_close_gate(home: &Home) -> Result<Option<UnixDatagram>, Error> {
    std::env::var_os("HALL_TEST_EVENTS")
        .filter(|_| enabled(SOCKET_CLOSE))
        .map(|sink| gate(home, &sink).map_err(|error| Error::Start(error.to_string())))
        .transpose()
}

pub fn before_socket_close(gate: Option<&UnixDatagram>) -> Result<(), Error> {
    if gate.is_some_and(|gate| !hold_at(gate, SOCKET_CLOSE)) {
        return Err(Error::Start("The test did not release the socket.".into()));
    }
    Ok(())
}

pub fn hall_idle(limit: Duration) -> Duration {
    std::env::var("HALL_TEST_HALL_IDLE_MS")
        .ok()
        .and_then(|ms| ms.parse::<u64>().ok())
        .filter(|ms| *ms > 0)
        .map_or(limit, |ms| Duration::from_millis(ms).min(limit))
}

fn gate(home: &Home, sink: &std::ffi::OsStr) -> std::io::Result<UnixDatagram> {
    let gate = UnixDatagram::bind(home.dir().join(".test-writer"))?;
    gate.connect(sink)?;
    gate.set_read_timeout(Some(TIME))?;
    gate.set_write_timeout(Some(TIME))?;
    Ok(gate)
}

fn hold_at(gate: &UnixDatagram, event: &str) -> bool {
    let mut command = [0];
    gate.send(event.as_bytes()).is_ok() && gate.recv(&mut command).is_ok() && command == *b"c"
}

pub fn enabled(mode: &str) -> bool {
    SINK.get().is_some() && std::env::var("HALL_TEST_HOLD").is_ok_and(|value| value == mode)
}

pub fn event(name: &str) {
    if let Some(sink) = SINK.get() {
        drop(sink.send(name.as_bytes()));
    }
}

pub fn short_time(mode: &str, limit: Duration) -> Duration {
    if enabled(mode) {
        return limit.min(Duration::from_millis(50));
    }
    limit
}
