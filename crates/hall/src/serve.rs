//! The one process that serves a home.

#[cfg(debug_assertions)]
mod probe;
mod requests;

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hall_core::entry::{SeatId, TalkId};
use hall_core::talk::MAIN;
use rustix::process::setsid;
use tokio::io::{AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::runtime::Builder;
use tokio::sync::{Semaphore, oneshot, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Instant, sleep, sleep_until, timeout};

use crate::door;
use crate::host::{self, Error, Home};
use crate::wire::{self, Command, Greeting, Hello, Lines, Request, Response, Source};
use crate::writer::{self, Ask, Clock};
use requests::{Dispatch, Refused};

const CONNECTIONS: usize = 4096;
const RESERVED: usize = 32;
const BAD_WORDS: usize = 5;
const FIRST_LINE: Duration = Duration::from_secs(3);
const WHY_WAIT: Duration = Duration::from_secs(3);
const WHY_SLOTS: usize = 8;
const IDLE: Duration = Duration::from_secs(15);
const HALL_IDLE: Duration = Duration::from_secs(60);
const NEXT_WAIT: Duration = Duration::from_secs(100);
const _: () = assert!(NEXT_WAIT.as_nanos() < crate::client::WAIT.as_nanos());
const ACCEPT_PAUSE: Duration = Duration::from_millis(10);
const DRAIN: Duration = Duration::from_secs(8);
const MAX_REQUESTS: usize = 65_536;
const MAX_UPDATES: usize = 100_000;

pub fn open(home: &Home) -> Result<String, Error> {
    crate::client::greet(home).map(|answer| open_text(&answer.version))
}

pub fn open_text(version: &str) -> String {
    format!(
        "The hall is open: hall {}",
        hall_core::text::escape(version)
    )
}

pub fn run(home: &Home) -> Result<(), Error> {
    home.prepare()?;
    host::keep_new_files_private();
    let Some(lock) = home.lock()? else {
        return Ok(());
    };
    let mut log = home.log()?;
    let result = run_locked(home, &lock, &mut log);
    match &result {
        Ok(()) => note(&mut log, "stop"),
        Err(Error::Start(reason)) => note(&mut log, reason),
        Err(_) => note(
            &mut log,
            "The process could not serve its home. Run hall serve.",
        ),
    }
    result
}

fn run_locked(home: &Home, lock: &host::Lock, log: &mut File) -> Result<(), Error> {
    setsid().map_err(start_error)?;
    std::env::set_current_dir("/").map_err(start_error)?;
    host::raise_file_limit().map_err(start_error)?;
    let socket = home.bind(lock)?;
    let runtime = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(start_error)?;
    note(log, "start");
    let result = runtime.block_on(async {
        let listener = UnixListener::from_std(socket).map_err(start_error)?;
        #[cfg(debug_assertions)]
        let hooks = probe::configure(home)?;
        #[cfg(not(debug_assertions))]
        let hooks = writer::Hooks::default();
        // The system keeps few pending connections, so the process accepts them during the replay.
        let (start, started) = oneshot::channel();
        let accepted = tokio::spawn(accept(
            listener,
            started,
            #[cfg(debug_assertions)]
            probe::socket_close_gate(home)?,
        ));
        #[cfg(debug_assertions)]
        probe::before_replay(home)?;
        let store = crate::store::Store::initialize(home, lock)
            .map_err(writer::Failure::from)
            .map_err(start_error)?;
        let (writer, thread) = writer::start(
            home.dir().to_path_buf(),
            home.owner(),
            store,
            Clock::default(),
            writer::free_space,
            hooks,
        )
        .map_err(writer::Failure::from)
        .map_err(start_error)?;
        let state = Dispatch::new(writer, home.dir().to_path_buf(), home.owner());
        let joined = tokio::task::spawn_blocking(move || {
            thread
                .join()
                .map_err(|_| {
                    Error::Start("The writer ended without an answer. Run hall serve.".into())
                })?
                .map_err(start_error)
        });
        let server = Arc::new(Server::new(state, home.owner()));
        start.send(Started { server, joined }).map_err(|_| {
            Error::Start("The process could not accept clients. Run hall serve.".into())
        })?;
        accepted.await.map_err(start_error)?
    });
    runtime.shutdown_timeout(DRAIN);
    result
}

fn start_error(error: impl ToString) -> Error {
    Error::Start(error.to_string())
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Life {
    Running,
    Draining,
    Stopped,
    Failed,
}

struct Server {
    dispatch: Dispatch,
    owner: u32,
    life: watch::Sender<Life>,
    waits: Waits,
    why: Semaphore,
}

impl Server {
    fn new(dispatch: Dispatch, owner: u32) -> Self {
        Self {
            dispatch,
            owner,
            life: watch::channel(Life::Running).0,
            waits: Waits::default(),
            why: Semaphore::new(WHY_SLOTS),
        }
    }
}

/// The process after its replay, and the end of its writer.
struct Started {
    server: Arc<Server>,
    joined: JoinHandle<Result<(), Error>>,
}

/// Accept clients from the bind to the end. They wait for their greeting until the replay is done.
async fn accept(
    listener: UnixListener,
    started: oneshot::Receiver<Started>,
    #[cfg(debug_assertions)] socket_close: Option<std::os::unix::net::UnixDatagram>,
) -> Result<(), Error> {
    let slots = peer_slots();
    let (ready, mut serving) = watch::channel(None);
    let mut peers = JoinSet::new();
    let mut state: Option<watch::Receiver<Arc<writer::Snapshot>>> = None;
    let mut idle_since = None;
    let idle = HALL_IDLE;
    #[cfg(debug_assertions)]
    let idle = probe::hall_idle(idle);
    #[cfg(debug_assertions)]
    let mut file_full = probe::enabled("file_table");
    let mut end = pin!(async {
        let Started { server, mut joined } = started.await.ok()?;
        let mut life = server.life.subscribe();
        ready.send_replace(Some(server.clone()));
        let result = tokio::select! {
            biased;
            result = &mut joined => Some(result),
            _ = life.wait_for(|life| *life != Life::Running) => None,
        };
        Some((server, joined, result))
    });
    let ended = loop {
        let quiet = peers.is_empty()
            && state
                .as_ref()
                .is_some_and(|state| state.borrow().open.is_empty());
        let deadline = if quiet {
            Some(*idle_since.get_or_insert_with(Instant::now) + idle)
        } else {
            idle_since = None;
            None
        };
        tokio::select! {
            biased;
            ended = &mut end => break ended,
            done = peers.join_next(), if !peers.is_empty() => drop(done),
            Ok(()) = async {
                match &mut state {
                    Some(state) => state.changed().await,
                    None => serving.changed().await,
                }
            } => {
                if state.is_none() {
                    state = serving.borrow_and_update().as_ref().map(|server| server.dispatch.writer.subscribe());
                }
            }
            accepted = listener.accept() => {
                #[cfg(debug_assertions)]
                let accepted = if std::mem::take(&mut file_full) {
                    Err(rustix::io::Errno::MFILE.into())
                } else { accepted };
                match accepted {
                    Ok((socket, _)) => spawn_peer(&mut peers, &slots, serving.clone(), socket),
                    Err(_) => {
                        #[cfg(debug_assertions)]
                        let started = std::time::Instant::now();
                        sleep(ACCEPT_PAUSE).await;
                        #[cfg(debug_assertions)]
                        if probe::enabled("file_table") {
                            probe::event(&format!("accept resumed {}", started.elapsed().as_micros()));
                        }
                    }
                }
            }
            () = async {
                if let Some(deadline) = deadline {
                    sleep_until(deadline).await;
                }
            }, if deadline.is_some() => {
                if let Some(server) = serving.borrow().as_ref() {
                    server.life.send_replace(Life::Draining);
                }
            }
        }
    };
    // The replay failed. Its caller has the reason, and the clients that wait get no greeting.
    let Some((server, joined, result)) = ended else {
        return Ok(());
    };
    let result = match result {
        Some(result) => result,
        None => {
            server.dispatch.writer.shutdown();
            joined.await
        }
    }
    .map_err(start_error)
    .and_then(|result| result);
    #[cfg(debug_assertions)]
    let result = result.and(probe::before_socket_close(socket_close.as_ref()));
    drop(listener);
    server.life.send_replace(if result.is_ok() {
        Life::Stopped
    } else {
        Life::Failed
    });
    if timeout(DRAIN, async {
        for _ in 0..CONNECTIONS {
            if peers.join_next().await.is_none() {
                break;
            }
        }
    })
    .await
    .is_err()
    {
        peers.abort_all();
    }
    result
}

fn admit(slots: &Arc<Semaphore>) -> Option<(tokio::sync::OwnedSemaphorePermit, bool)> {
    let permit = slots.clone().try_acquire_owned().ok()?;
    Some((permit, slots.available_permits() < RESERVED))
}

fn spawn_peer(
    peers: &mut JoinSet<()>,
    slots: &Arc<Semaphore>,
    mut serving: watch::Receiver<Option<Arc<Server>>>,
    socket: UnixStream,
) {
    let Some((permit, reserved)) = admit(slots) else {
        return;
    };
    peers.spawn(async move {
        let server = match serving.wait_for(Option::is_some).await {
            Ok(server) => server.clone(),
            Err(_) => return,
        };
        if let Some(server) = server {
            connection(socket, &server, reserved).await;
        }
        drop(permit);
    });
}

async fn connection(socket: UnixStream, server: &Server, reserved: bool) {
    if !wire::is_user(&socket, server.owner).is_ok_and(|same| same) {
        return;
    }
    let (input, mut out) = socket.into_split();
    let mut reader = Lines::new(BufReader::new(input));
    let mut life = server.life.subscribe();
    let greeting = Greeting {
        protocol: wire::PROTOCOL,
        version: env!("CARGO_PKG_VERSION").into(),
    };
    if !send(&mut out, &greeting).await {
        return;
    }
    let hello = timeout(FIRST_LINE, reader.read::<Hello>()).await;
    match hello {
        Ok(Ok(Some(Hello {
            stop: Some(stop), ..
        }))) => {
            stop_process(server, &mut life, &mut out, stop.door).await;
            return;
        }
        Ok(Ok(Some(hello))) if hello.protocol == wire::PROTOCOL => (),
        Ok(Ok(Some(_))) => {
            send(&mut out, &Response::text(5, wire::INCOMPATIBLE)).await;
            return;
        }
        Ok(Err(error)) => {
            refuse_frame(&mut out, &error).await;
            return;
        }
        _ => return,
    }
    let idle = IDLE;
    #[cfg(debug_assertions)]
    let idle = probe::short_time("short_idle", idle);
    let mut wrong = 0;
    for _ in 0..MAX_REQUESTS {
        if *life.borrow_and_update() != Life::Running {
            return;
        }
        let request = tokio::select! {
            biased;
            _ = life.changed() => return,
            line = timeout(idle, reader.read::<Request>()) => match line {
                Ok(Ok(Some(request))) => request,
                Ok(Err(error)) => {
                    if !refuse_frame(&mut out, &error).await || !matches!(error, wire::Error::Frame) { return; }
                    continue;
                }
                _ => return,
            }
        };
        if matches!(request.call, Command::ServeStop {}) {
            if stop_process(server, &mut life, &mut out, request.door).await {
                return;
            }
            continue;
        }
        if reserved && !request.call.priority() {
            send(&mut out, &Refused::from(writer::Error::Busy).response()).await;
            return;
        }
        let limit = AnswerLimit::for_command(&request.call);
        let why_slot = if matches!(limit, AnswerLimit::Why(_)) {
            tokio::select! {
                biased;
                permit = timeout(WHY_WAIT, server.why.acquire()) => match permit {
                    Ok(Ok(permit)) => Some(permit),
                    Ok(Err(_)) => return,
                    Err(_) => {
                        if !send(&mut out, &Refused::from(writer::Error::Busy).response()).await {
                            return;
                        }
                        continue;
                    }
                },
                _ = life.changed() => return,
                _ = reader.interrupted() => return,
            }
        } else {
            None
        };
        let result = match request.call {
            Command::Next { word, wait: true } => {
                tokio::select! {
                    biased;
                    _ = reader.interrupted() => return,
                    answer = next(server, &word, request.door) => answer,
                }
            }
            Command::Watch { talk, follow: true } => {
                tokio::select! {
                    biased;
                    _ = reader.interrupted() => return,
                    open = follow(&server.dispatch, talk.as_deref(), &mut out) => if !open { return; },
                }
                continue;
            }
            call @ Command::Verify { .. } => {
                tokio::select! {
                    biased;
                    _ = life.changed() => return,
                    _ = reader.interrupted() => return,
                    answer = server.dispatch.call(request.door, call) => answer,
                }
            }
            call => server.dispatch.call(request.door, call).await,
        };
        let response = match result {
            Ok(response) => response,
            Err(error) => {
                wrong += usize::from(error.bad_word());
                error.response()
            }
        };
        let sent = send_response(&mut out, response, limit).await;
        drop(why_slot);
        if sent == Sent::Lost || wrong >= BAD_WORDS {
            return;
        }
    }
}

async fn stop_process(
    server: &Server,
    life: &mut watch::Receiver<Life>,
    out: &mut (impl AsyncWrite + Unpin),
    source: Source,
) -> bool {
    if door::access(door::needs(&Command::ServeStop {}), source, None) != door::Access::Source {
        return !send(
            out,
            &Response::text(5, "Use a terminal to run hall serve --stop."),
        )
        .await;
    }
    if server.life.send_if_modified(|life| {
        if *life != Life::Running {
            return false;
        }
        *life = Life::Draining;
        true
    }) {
        server.dispatch.writer.shutdown();
        #[cfg(debug_assertions)]
        probe::event("draining");
    }
    let response = stopped(life).await;
    send(out, &response).await;
    true
}

async fn stopped(life: &mut watch::Receiver<Life>) -> Response {
    match life
        .wait_for(|life| matches!(life, Life::Stopped | Life::Failed))
        .await
        .as_deref()
    {
        Ok(Life::Stopped) => {
            Response::text(0, "The hall stopped. Run hall serve to start it again.")
        }
        _ => Refused::from(writer::Error::Offline).response(),
    }
}

async fn refuse_frame(out: &mut (impl AsyncWrite + Unpin), error: &wire::Error) -> bool {
    if matches!(error, wire::Error::Io(_)) {
        return false;
    }
    send(out, &Response::text(2, error.to_string())).await
}

async fn send(out: &mut (impl AsyncWrite + Unpin), value: &impl serde::Serialize) -> bool {
    send_frame(out, value).await.is_ok()
}

async fn send_frame(
    out: &mut (impl AsyncWrite + Unpin),
    value: &impl serde::Serialize,
) -> Result<(), wire::Error> {
    timeout(FIRST_LINE, wire::write(out, value))
        .await
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))?
}

enum AnswerLimit {
    Why(TalkId),
    Read,
    Act,
}

impl AnswerLimit {
    fn for_command(call: &Command) -> Self {
        if let Command::Why { talk, .. } = call
            && let Ok(id) = requests::talk_id(talk)
        {
            return Self::Why(id);
        }
        if call.is_read() {
            Self::Read
        } else {
            Self::Act
        }
    }
}

#[derive(Eq, PartialEq)]
enum Sent {
    Original,
    Short,
    Lost,
}

fn prepare(response: &Response, limit: &AnswerLimit) -> Result<(Vec<u8>, Sent), wire::Error> {
    let frame = match limit {
        AnswerLimit::Why(_) => wire::encode_why(response),
        AnswerLimit::Read | AnswerLimit::Act => wire::encode(response),
    };
    match frame {
        Ok(bytes) => Ok((bytes, Sent::Original)),
        Err(wire::Error::Size) => {
            let short = match limit {
                AnswerLimit::Why(id) => Response::text(
                    2,
                    format!(
                        "The answer is too long. Run hall why {} ENTRY.",
                        id.as_str()
                    ),
                ),
                AnswerLimit::Read => Response::text(2, "The answer is too long. Run hall watch."),
                AnswerLimit::Act => Response::text(
                    5,
                    "Not known if saved. Run the same command again. A repeat is safe.",
                ),
            };
            Ok((wire::encode(&short)?, Sent::Short))
        }
        Err(error) => Err(error),
    }
}

async fn send_response(
    out: &mut (impl AsyncWrite + Unpin),
    response: Response,
    limit: AnswerLimit,
) -> Sent {
    let frame = if matches!(limit, AnswerLimit::Why(_)) {
        match tokio::task::spawn_blocking(move || prepare(&response, &limit)).await {
            Ok(frame) => frame,
            Err(_) => return Sent::Lost,
        }
    } else {
        prepare(&response, &limit)
    };
    if let Ok((bytes, sent)) = frame
        && timeout(FIRST_LINE, out.write_all(&bytes))
            .await
            .is_ok_and(|result| result.is_ok())
    {
        return sent;
    }
    Sent::Lost
}

async fn next(server: &Server, word: &str, source: Source) -> Result<Response, Refused> {
    let dispatch = &server.dispatch;
    let (id, seat) = dispatch.seat(word).await?;
    let (ticket, mut replaced) = server.waits.park((id.clone(), seat))?;
    #[cfg(debug_assertions)]
    probe::event("parked");
    let mut state = dispatch.writer.subscribe();
    let ask = Ask::Next {
        wait: true,
        relay: matches!(source, Source::Relay),
    };
    let delay = NEXT_WAIT;
    #[cfg(debug_assertions)]
    let delay = probe::short_time("short_wait", delay);

    let answer = tokio::select! {
        biased;
        _ = &mut replaced => Ok(Response::text(0, "A newer wait took this seat. You can stop here.")),
        done = timeout(delay, ready(&mut state, &id, seat)) => match done {
            Ok(Ok(())) => dispatch.show(id, seat, source, ask).await,
            Ok(Err(error)) => Err(error),
            Err(_) => Ok(Response::text(0, format!(
                "Nothing yet. The talk goes on, and your seat is not finished.\nRun this again: hall next {word} --wait\nIt waits up to {} seconds by itself. Repeat it until you get a card or the result. Do not write a loop.",
                NEXT_WAIT.as_secs()
            ))),
        },
    };
    drop(ticket);
    answer
}

async fn ready(
    state: &mut watch::Receiver<Arc<writer::Snapshot>>,
    id: &TalkId,
    seat: SeatId,
) -> Result<(), Refused> {
    for _ in 0..MAX_UPDATES {
        {
            let snapshot = state.borrow_and_update();
            if snapshot.offline {
                return Err(writer::Error::Offline.into());
            }
            let Some(active) = snapshot.talk(id)? else {
                return Ok(());
            };
            if active.frozen {
                return Err(writer::Error::Frozen.into());
            }
            let talk = &active.saved.talk;
            let is_due = talk.is_due(MAIN, seat).ok_or(writer::Error::Damaged)?;
            let order = talk.newest_order();
            if is_due || order != 0 && talk.last_shown_order(seat) != Some(order) {
                return Ok(());
            }
        }
        state.changed().await.map_err(|_| writer::Error::Offline)?;
    }
    Err(writer::Error::Busy.into())
}

async fn follow(
    dispatch: &Dispatch,
    talk: Option<&str>,
    out: &mut (impl AsyncWrite + Unpin),
) -> bool {
    let mut state = dispatch.writer.subscribe();
    let mut previous = String::new();
    for _ in 0..MAX_UPDATES {
        let snapshot = state.borrow_and_update().clone();
        match dispatch.watch(&snapshot, talk).await {
            Ok((mut response, ended)) => {
                response.more = !ended;
                if ended || response.text != previous {
                    #[cfg(debug_assertions)]
                    let first = previous.is_empty();
                    previous.clone_from(&response.text);
                    match send_response(out, response, AnswerLimit::Read).await {
                        Sent::Lost => return false,
                        Sent::Short => return true,
                        Sent::Original => (),
                    }
                    #[cfg(debug_assertions)]
                    if first && !ended {
                        probe::event("following");
                    }
                    if ended {
                        return true;
                    }
                }
            }
            Err(error) => return send(out, &error.response()).await,
        }
        if state.changed().await.is_err() {
            break;
        }
    }
    send(out, &Refused::from(writer::Error::Offline).response()).await
}

type Seat = (TalkId, SeatId);
type WaitMap = BTreeMap<Seat, (Arc<()>, oneshot::Sender<()>)>;

#[derive(Default)]
struct Waits(Mutex<WaitMap>);

impl Waits {
    fn park(&self, seat: Seat) -> Result<(Ticket<'_>, oneshot::Receiver<()>), Refused> {
        let mut waits = self.0.lock().map_err(|_| writer::Error::Offline)?;
        let token = Arc::new(());
        let (send, receive) = oneshot::channel();
        if let Some((_, old)) = waits.insert(seat.clone(), (token.clone(), send)) {
            drop(old);
        }
        Ok((
            Ticket {
                waits: self,
                seat,
                token,
            },
            receive,
        ))
    }
}

struct Ticket<'a> {
    waits: &'a Waits,
    seat: Seat,
    token: Arc<()>,
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        if let Ok(mut waits) = self.waits.0.lock()
            && waits
                .get(&self.seat)
                .is_some_and(|(token, _)| Arc::ptr_eq(token, &self.token))
        {
            waits.remove(&self.seat);
        }
        #[cfg(debug_assertions)]
        probe::event("left");
    }
}

fn note(log: &mut File, text: &str) {
    // A lost log line must not stop the writer when the disk is full.
    drop(writeln!(log, "{text}"));
}

fn peer_slots() -> Arc<Semaphore> {
    #[cfg(debug_assertions)]
    if probe::enabled("reserve_one") {
        return Arc::new(Semaphore::new(RESERVED + 1));
    }
    Arc::new(Semaphore::new(CONNECTIONS))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn a_peer_of_a_different_user_gets_no_greeting() {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))
            .unwrap_or_else(|error| panic!("{error}"));
        let owner = rustix::process::geteuid().as_raw();
        let (writer, join) = writer::start_for_test(
            dir.path().to_path_buf(),
            owner,
            Clock::default(),
            writer::free_space,
            writer::Hooks::default(),
        )
        .unwrap_or_else(|error| panic!("{error}"));
        let dispatch = Dispatch::new(writer.clone(), dir.path().to_path_buf(), owner);
        let server = Server::new(dispatch, owner ^ 1);
        let (socket, mut peer) = UnixStream::pair().unwrap_or_else(|error| panic!("{error}"));
        let mut byte = [0];
        let answer = timeout(Duration::from_secs(5), async {
            let (answer, ()) =
                tokio::join!(peer.read(&mut byte), connection(socket, &server, false));
            answer
        })
        .await;
        writer.shutdown();
        assert!(join.join().is_ok_and(|result| result.is_ok()));
        assert!(matches!(answer, Ok(Ok(0))), "{answer:?}");
    }

    #[tokio::test]
    async fn a_why_peer_gets_busy_when_eight_slots_stay_taken() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let owner = rustix::process::geteuid().as_raw();
        let (writer, join) = writer::start_for_test(
            dir.path().to_path_buf(),
            owner,
            Clock::default(),
            writer::free_space,
            writer::Hooks::default(),
        )
        .unwrap();
        let server = Server::new(
            Dispatch::new(writer.clone(), dir.path().to_path_buf(), owner),
            owner,
        );
        let held = server.why.try_acquire_many(8).unwrap();
        let (socket, peer) = UnixStream::pair().unwrap();
        let (input, mut out) = peer.into_split();
        let answer = timeout(Duration::from_secs(5), async {
            let (answer, ()) = tokio::join!(
                async {
                    let mut lines = Lines::new(BufReader::new(input));
                    assert!(lines.read::<Greeting>().await.unwrap().is_some());
                    wire::write(
                        &mut out,
                        &Hello {
                            protocol: wire::PROTOCOL,
                            stop: None,
                        },
                    )
                    .await
                    .unwrap();
                    wire::write(
                        &mut out,
                        &Request {
                            door: Source::Agent,
                            call: Command::Why {
                                talk: "tmissing".into(),
                                entry: None,
                            },
                        },
                    )
                    .await
                    .unwrap();
                    let start = std::time::Instant::now();
                    let response = lines.read::<Response>().await.unwrap().unwrap();
                    drop(out);
                    (response, start.elapsed())
                },
                connection(socket, &server, false)
            );
            answer
        })
        .await;
        drop(held);
        writer.shutdown();
        assert!(join.join().is_ok_and(|result| result.is_ok()));
        let (response, elapsed) = answer.unwrap();
        assert_eq!(response.exit, 5);
        assert_eq!(
            response.text,
            "The hall is busy. Run the same command again."
        );
        assert!(elapsed >= Duration::from_secs(3), "{elapsed:?}");
    }

    #[tokio::test]
    async fn an_oversize_answer_gets_one_short_wire_frame() {
        for (command, bytes, exit, text) in [
            (
                serde_json::json!({"op":"why","talk":"tabcd"}),
                16_777_216,
                2,
                "The answer is too long. Run hall why tabcd ENTRY.",
            ),
            (
                serde_json::json!({"op":"watch","follow":true}),
                1_048_576,
                2,
                "The answer is too long. Run hall watch.",
            ),
            (
                serde_json::json!({"op":"say","code":"code","body":""}),
                1_048_576,
                5,
                "Not known if saved. Run the same command again. A repeat is safe.",
            ),
        ] {
            let command = serde_json::from_value(command).unwrap_or_else(|error| panic!("{error}"));
            // The JSON prefix and suffix occupy 20 bytes. The newline is not part of the limit.
            for extra in [0, 1] {
                let large = Response::text(0, "x".repeat(bytes - 20 + extra));
                let (mut out, mut peer) =
                    UnixStream::pair().unwrap_or_else(|error| panic!("{error}"));
                let (sent, frame) = timeout(Duration::from_secs(3), async {
                    tokio::join!(
                        async {
                            let sent =
                                send_response(&mut out, large, AnswerLimit::for_command(&command))
                                    .await;
                            drop(out);
                            sent
                        },
                        async {
                            let mut frame = Vec::new();
                            (&mut peer)
                                .take(16_777_218)
                                .read_to_end(&mut frame)
                                .await
                                .unwrap();
                            frame
                        },
                    )
                })
                .await
                .unwrap();
                assert_eq!(frame.iter().filter(|&&byte| byte == b'\n').count(), 1);
                let response: Response = serde_json::from_slice(&frame).unwrap();
                if extra == 0 {
                    assert!(
                        matches!(sent, Sent::Original),
                        "An answer at {bytes} bytes must fit."
                    );
                    assert_eq!(frame.len(), bytes + 1);
                    assert_eq!(response.text.len(), bytes - 20);
                } else {
                    assert!(
                        matches!(sent, Sent::Short),
                        "An answer at {} bytes must be short.",
                        bytes + 1
                    );
                    assert_eq!(response.exit, exit);
                    assert_eq!(response.text, text);
                    assert!(!response.more);
                }
            }
        }
    }

    #[test]
    fn the_idle_and_wait_limits() {
        assert_eq!(IDLE, Duration::from_secs(15));
        assert_eq!(NEXT_WAIT, Duration::from_secs(100));
    }

    #[test]
    fn the_last_thirty_two_places_are_reserved() {
        let slots = peer_slots();
        let permits: Vec<_> = (0..4096)
            .map(|n| {
                let (permit, reserved) =
                    admit(&slots).unwrap_or_else(|| panic!("No place for peer {n}"));
                assert_eq!(reserved, n >= 4064, "Wrong reserve at peer {n}");
                permit
            })
            .collect();
        assert!(admit(&slots).is_none());
        drop(permits);
        assert!(admit(&slots).is_some());
    }
}
