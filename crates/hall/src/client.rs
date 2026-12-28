//! The local client keeps the exact request bytes until it has an answer.

mod pending;

use std::io;
use std::os::unix::net::UnixStream as Local;
use std::time::{Duration, Instant};

use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::runtime::{Builder, Runtime};
use tokio::time::{sleep, timeout};

use crate::host::{Error, Home};
use crate::wire::{self, Command, Greeting, Hello, Lines, Request, Response};

const NO_PROCESS_TO_STOP: &str = "The hall is not open. There is nothing to stop.";
const RETRY: Duration = Duration::from_secs(10);
/// How long a client waits for a place in the queue of the process.
const PLACE: Duration = Duration::from_secs(2);
const FIRST: Duration = Duration::from_secs(15);
// The short command waits 10 s for the socket and two times FIRST for the greeting.
const APART: Duration = Duration::from_secs(45);
pub(super) const WAIT: Duration = Duration::from_secs(110);
// A full check reads each row of the store.
const VERIFY: Duration = Duration::from_secs(120);
const MAX_TRIES: usize = 64;
const MAX_FRAMES: usize = 100_000;

pub fn greet(home: &Home) -> Result<Greeting, Error> {
    greet_with(home, false)
}

pub fn greet_apart(home: &Home) -> Result<Greeting, Error> {
    greet_with(home, true)
}

fn greet_with(home: &Home, apart: bool) -> Result<Greeting, Error> {
    let socket = match home.connect()? {
        Some(socket) => socket,
        None => start_now(home, apart)?,
    };
    let runtime = runtime()?;
    runtime.block_on(async {
        match greet_on(home, socket, None).await? {
            Some(answer) => Ok(answer),
            None => greet_again(home, apart).await,
        }
    })
}

async fn greet_on(
    home: &Home,
    socket: Local,
    end: Option<Instant>,
) -> Result<Option<Greeting>, Error> {
    let mut socket = match connected(home, socket) {
        Ok(socket) => socket,
        Err(Error::Silent(_)) => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut lines = Lines::new(BufReader::new(&mut socket));
    let answer = match greeting(home, &mut lines, remaining(FIRST, end), false).await {
        Ok(answer) => answer,
        Err(Error::Silent(_)) => return Ok(None),
        Err(error) => return Err(error),
    };
    let hello = Hello {
        protocol: wire::PROTOCOL,
        stop: None,
    };
    timeout(remaining(FIRST, end), wire::write(&mut socket, &hello))
        .await
        .map_err(|_| Error::Silent(home.log_path()))?
        .map_err(|_| Error::Silent(home.log_path()))?;
    Ok(Some(answer))
}

async fn greet_again(home: &Home, apart: bool) -> Result<Greeting, Error> {
    let mut retry = Retry::new(Instant::now(), RETRY, jitter(46));
    for _ in 0..MAX_TRIES {
        let Some(delay) = retry.delay(Instant::now()) else {
            break;
        };
        sleep(delay).await;
        if Instant::now() >= retry.end {
            break;
        }
        let socket = match home.connect()? {
            Some(socket) => socket,
            None => match start_before(home, apart, retry.end) {
                Ok(socket) => socket,
                Err(Error::Silent(_)) => break,
                Err(error) => return Err(error),
            },
        };
        if let Some(answer) = greet_on(home, socket, Some(retry.end)).await? {
            return Ok(answer);
        }
    }
    Err(Error::Silent(home.log_path()))
}

/// Send one command, but do not start the process. A person can have stopped it.
pub fn call_open(home: &Home, request: Request) -> Response {
    call_open_or(home, request, None)
}

pub(crate) fn call_open_or(home: &Home, request: Request, missing: Option<&str>) -> Response {
    run(home, request, false, false, missing, &mut |_| Ok(()))
        .unwrap_or_else(|error| Response::text(5, error.to_string()))
}

/// Send one command. End the follow if the caller can not show a view.
pub fn call(
    home: &Home,
    request: Request,
    mut follow: impl FnMut(&Response) -> io::Result<()>,
) -> Response {
    let start = request.call.may_start();
    run(home, request, start, false, None, &mut follow)
        .unwrap_or_else(|error| Response::text(5, error.to_string()))
}

pub fn call_apart(home: &Home, request: Request) -> Response {
    let start = request.call.may_start();
    run(home, request, start, true, None, &mut |_| Ok(()))
        .unwrap_or_else(|error| Response::text(5, error.to_string()))
}

fn run(
    home: &Home,
    mut request: Request,
    start: bool,
    apart: bool,
    missing: Option<&str>,
    follow: &mut impl FnMut(&Response) -> io::Result<()>,
) -> Result<Response, Error> {
    let runtime = runtime()?;
    let apart = apart || goes_on(&request.call);
    let Some(socket) = initial(home, start, apart)? else {
        let text = match &request.call {
            Command::ServeStop {} => NO_PROCESS_TO_STOP,
            call if call.is_read() => "Nothing shown. Run hall serve.",
            _ => "Nothing was saved. Run hall serve.",
        };
        return Ok(Response::text(5, missing.unwrap_or(text)));
    };
    let pending = if let Command::Open { id, .. } = &mut request.call {
        id.clear();
        let bytes = wire::encode(&request.call).map_err(client_frame)?;
        let pending = pending::Open::hold(home, &bytes)?;
        if let Command::Open { id, .. } = &mut request.call {
            id.clone_from(&pending.id);
        }
        Some(pending)
    } else {
        match &mut request.call {
            Command::Order { id, .. } | Command::Rule { id, .. } | Command::Stop { id, .. }
                if id.is_empty() =>
            {
                *id = pending::new_id()?;
            }
            _ => (),
        }
        None
    };
    let stop = matches!(request.call, Command::ServeStop {});
    let mut bytes = wire::encode(&Hello {
        protocol: wire::PROTOCOL,
        stop: stop.then_some(wire::StopHello { door: request.door }),
    })
    .map_err(client_frame)?;
    if !stop {
        bytes.extend(wire::encode(&request).map_err(client_frame)?);
    }
    let answer = runtime.block_on(async {
        let attempt = Attempt {
            home,
            bytes: &bytes,
            command: &request.call,
            start,
            apart,
        };
        match attempt.send(socket, FIRST, None, follow).await? {
            Some(response) => Ok(response),
            None => match &request.call {
                // The lost act can have closed its step. A second one would then count for the next.
                Command::Silent { talk, at: None, .. } => Ok(Response::text(
                    5,
                    format!("Not known if saved. Run hall due {talk}."),
                )),
                _ => attempt.retry(follow).await,
            },
        }
    })?;
    if let Some(pending) = pending {
        let words_missing = answer
            .data
            .as_ref()
            .is_some_and(|data| data["words_saved"] == false);
        if answer.exit != 5 && !words_missing && pending.remove().is_err() {
            let mut answer = answer;
            answer.text.push_str(
                "\nThe hall could not confirm removal of the request file. Check hall watch before you open again.\n",
            );
            return Ok(answer);
        }
    }
    Ok(answer)
}

fn initial(home: &Home, may_start: bool, apart: bool) -> Result<Option<Local>, Error> {
    match home.connect()? {
        None if may_start => start_now(home, apart).map(Some),
        None => wait_for_place(home),
        socket => Ok(socket),
    }
}

fn start_now(home: &Home, apart: bool) -> Result<Local, Error> {
    if apart {
        home.start_apart(Instant::now() + APART)
    } else {
        home.start()
    }
}

fn start_before(home: &Home, apart: bool, end: Instant) -> Result<Local, Error> {
    if apart {
        home.start_apart(end)
    } else {
        home.start_until(end)
    }
}

/// With many clients at the same time, the queue of an open process can be full for a moment. The
/// socket then refuses a client in the same way as the socket of an ended process.
fn wait_for_place(home: &Home) -> Result<Option<Local>, Error> {
    let mut retry = Retry::new(Instant::now(), PLACE, jitter(46));
    for _ in 0..MAX_TRIES {
        let Some(delay) = retry.delay(Instant::now()) else {
            break;
        };
        std::thread::sleep(delay);
        if let Some(socket) = home.connect()? {
            return Ok(Some(socket));
        }
    }
    Ok(None)
}

/// The program can work for hours after this call, so it must not start the process itself.
fn goes_on(call: &Command) -> bool {
    matches!(
        call,
        Command::Run { .. } | Command::Watch { follow: true, .. }
    )
}

struct Attempt<'a> {
    home: &'a Home,
    bytes: &'a [u8],
    command: &'a Command,
    start: bool,
    apart: bool,
}

impl Attempt<'_> {
    async fn send(
        &self,
        socket: Local,
        first: Duration,
        retry_end: Option<Instant>,
        follow: &mut impl FnMut(&Response) -> io::Result<()>,
    ) -> Result<Option<Response>, Error> {
        let socket = match connected(self.home, socket) {
            Ok(socket) => socket,
            Err(Error::Silent(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        let (input, mut output) = socket.into_split();
        let mut lines = Lines::new(BufReader::new(input));
        let stop = matches!(self.command, Command::ServeStop {});
        match greeting(self.home, &mut lines, first, stop).await {
            Ok(_) => (),
            Err(Error::Silent(_)) => return Ok(None),
            Err(error) => return Err(error),
        }
        if !timeout(remaining(first, retry_end), output.write_all(self.bytes))
            .await
            .is_ok_and(|result| result.is_ok())
        {
            return Ok(None);
        }
        if stop {
            let reply = timeout(remaining(FIRST, retry_end), lines.read::<wire::StopReply>()).await;
            return Ok(match reply {
                Ok(Ok(Some(reply))) => Some(Response::text(reply.exit, reply.text)),
                _ => None,
            });
        }
        let mut deadline = Some(remaining(reply_timeout(self.command), retry_end));
        for _ in 0..MAX_FRAMES {
            let line = match deadline {
                Some(time) => match timeout(time, lines.response(self.command)).await {
                    Ok(line) => line,
                    Err(_) => return Ok(None),
                },
                None => lines.response(self.command).await,
            };
            match line {
                Ok(Some(response)) if response.more => {
                    if !matches!(self.command, Command::Watch { follow: true, .. }) {
                        return Ok(None);
                    }
                    if follow(&response).is_err() {
                        return Ok(Some(Response::text(0, "")));
                    }
                    deadline = None;
                }
                Ok(Some(response)) => return Ok(Some(response)),
                _ => return Ok(None),
            }
        }
        Ok(None)
    }

    async fn retry(
        &self,
        follow: &mut impl FnMut(&Response) -> io::Result<()>,
    ) -> Result<Response, Error> {
        let mut retry = Retry::new(Instant::now(), RETRY, jitter(46));
        let end = retry.end;
        sleep(jitter(1001)).await;
        let mut can_start = self.start;
        for _ in 0..MAX_TRIES {
            if Instant::now() >= end {
                break;
            }
            let socket = match self.home.connect()? {
                None if matches!(self.command, Command::ServeStop {}) => {
                    return Ok(Response::text(5, NO_PROCESS_TO_STOP));
                }
                None if can_start => {
                    can_start = false;
                    match start_before(self.home, self.apart, end) {
                        Ok(socket) => Some(socket),
                        Err(Error::Silent(_)) => None,
                        Err(error) => return Err(error),
                    }
                }
                socket => socket,
            };
            if let Some(socket) = socket
                && let Some(answer) = self
                    .send(socket, remaining(FIRST, Some(end)), Some(end), follow)
                    .await?
            {
                return Ok(answer);
            }
            let Some(delay) = retry.delay(Instant::now()) else {
                break;
            };
            sleep(delay).await;
        }
        Ok(Response::text(
            5,
            if self.command.is_read() {
                "Nothing shown. Run the same command again."
            } else {
                "Not known if saved. Run the same command again. A repeat is safe."
            },
        ))
    }
}

struct Retry {
    end: Instant,
    next: Duration,
}

impl Retry {
    fn new(now: Instant, limit: Duration, jitter: Duration) -> Self {
        Self {
            end: now + limit,
            next: Duration::from_millis(5) + jitter,
        }
    }

    fn delay(&mut self, now: Instant) -> Option<Duration> {
        let left = self.end.checked_duration_since(now)?;
        if left.is_zero() {
            return None;
        }
        let delay = self.next.min(left);
        self.next = (self.next * 2).min(Duration::from_secs(1));
        Some(delay)
    }
}

fn reply_timeout(command: &Command) -> Duration {
    match command {
        Command::Next { wait: true, .. } => WAIT,
        Command::Verify { .. } => VERIFY,
        _ => FIRST,
    }
}

fn remaining(max: Duration, end: Option<Instant>) -> Duration {
    end.map_or(max, |end| {
        end.saturating_duration_since(Instant::now()).min(max)
    })
}

fn jitter(bound: u64) -> Duration {
    let mut bytes = [0; 8];
    match getrandom::fill(&mut bytes) {
        Ok(()) => Duration::from_millis(u64::from_le_bytes(bytes) % bound),
        Err(_) => Duration::from_millis(bound / 2),
    }
}

fn connected(home: &Home, socket: Local) -> Result<UnixStream, Error> {
    let at = |source: io::Error| Error::Io {
        path: home.log_path(),
        source,
    };
    socket.set_nonblocking(true).map_err(at)?;
    let socket = UnixStream::from_std(socket).map_err(at)?;
    check_peer(home, wire::is_user(&socket, home.owner()))?;
    #[cfg(debug_assertions)]
    socket_queued();
    Ok(socket)
}

#[cfg(debug_assertions)]
fn socket_queued() {
    if std::env::var("HALL_TEST_HOLD").is_ok_and(|hold| hold == "before_socket_close")
        && let Some(sink) = std::env::var_os("HALL_TEST_EVENTS")
        && let Ok(events) = std::os::unix::net::UnixDatagram::unbound()
        && events.set_nonblocking(true).is_ok()
    {
        drop(events.send_to(b"client queued", sink));
    }
}

fn check_peer(home: &Home, peer: io::Result<bool>) -> Result<(), Error> {
    match peer {
        Ok(true) => Ok(()),
        Ok(false) => Err(Error::OtherUser),
        Err(source) if source.kind() == io::ErrorKind::NotConnected => {
            Err(Error::Silent(home.log_path()))
        }
        Err(source) => Err(Error::Io {
            path: home.log_path(),
            source,
        }),
    }
}

async fn greeting(
    home: &Home,
    lines: &mut Lines<impl tokio::io::AsyncBufRead + Unpin>,
    time: Duration,
    stop: bool,
) -> Result<Greeting, Error> {
    match timeout(time, lines.read::<Greeting>()).await {
        Ok(Ok(Some(greeting))) if stop || greeting.protocol == wire::PROTOCOL => Ok(greeting),
        Ok(Ok(Some(_))) => Err(Error::Protocol),
        _ => Err(Error::Silent(home.log_path())),
    }
}

fn runtime() -> Result<Runtime, Error> {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| Error::Start(error.to_string()))
}

fn client_frame(error: wire::Error) -> Error {
    Error::Start(error.to_string())
}

#[cfg(test)]
mod tests;
