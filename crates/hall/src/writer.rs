//! The writer owns the log and publishes state only after the outer commit.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, Weak, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hall_core::engine::{
    self, Control, Env, Extent, GiveOrder, Input, Open, Planned, Reply, Rule, Say, Silent, Stop,
};
use hall_core::entry::{Action, Arrival, Door, EntryNo, Place, RequestId, SeatId, TalkId};
use hall_core::format::{Format, FormatError};
use hall_core::integrity::{Form, TAG_ALPHABET, forms, tag, word};
use hall_core::talk::{MAIN, Saved, Talk};
use hall_core::text::{self, AnswerInput, Field, OptionId};
use hall_core::view::{self, CliCard, Output, ReadEntry, SeatCard, Viewer};
use rusqlite::{Connection, TransactionBehavior};
use thiserror::Error;
use tokio::sync::{oneshot, watch};

use crate::{
    host,
    store::{self, Loaded, Store},
};

const MAX_OPEN: u32 = 200;
const MAX_BATCH: usize = 1_024;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_REQUEST: usize = 1024 * 1024 + 1024;
static MAX_FAMILIES: LazyLock<Result<usize, FormatError>> = LazyLock::new(|| {
    Format::names().try_fold(0, |most, name| {
        Ok(most.max(usize::from(Format::builtin(name)?.seat_range().1)))
    })
});
const MIN_DISK: u64 = 64 * 1024 * 1024;
const QUEUE: usize = 4096;
const RESERVED: usize = 32;
const MAX_WAIT: Duration = Duration::from_secs(60);
const RETRY: Duration = Duration::from_secs(1);
const WORDS_STAGE: &str = ".words-";
const CLEANUP_LIMIT: usize = 4096;

pub struct NewTalk {
    pub id: RequestId,
    pub format: String,
    pub question: String,
    pub options: Vec<String>,
    pub seats: u16,
    pub width: u16,
    pub groups: u16,
    pub ruling: bool,
    pub stay: bool,
    pub again: bool,
    pub door: Door,
    pub families: Vec<(String, u16)>,
}

pub enum Answer {
    Cli { head: Vec<String>, body: String },
    Relay(String),
}

pub enum Ask {
    Next { wait: bool, relay: bool },
    Page { page: u16, wait: bool },
    Entry(EntryNo),
}

pub enum Call {
    Join {
        seat: SeatId,
        family: Option<String>,
        door: Door,
    },
    Say {
        code: String,
        answer: Answer,
        door: Door,
    },
    Order {
        id: RequestId,
        actor: Control,
        text: String,
        from: Option<String>,
        retire: Option<u32>,
    },
    Rule {
        id: RequestId,
        actor: Control,
        run: u32,
        choice: Option<OptionId>,
        reason: String,
    },
    Stop {
        id: RequestId,
        actor: Control,
        reason: Option<String>,
    },
    Silent {
        seat: SeatId,
        actor: Control,
        /// The place and the newest order that the sender saw.
        at: Option<(Place, u32)>,
    },
    Show {
        seat: SeatId,
        door: Door,
        ask: Ask,
    },
    Limit,
}

/// The caller checks the door and seat word before it submits a call.
pub enum Request {
    Open(NewTalk),
    Talk { id: TalkId, call: Call },
}

pub struct Opened {
    pub id: TalkId,
    pub entry: EntryNo,
    pub lead: String,
    pub seats: Vec<(SeatId, String, Option<String>)>,
    pub extent: Extent,
    pub new: bool,
    /// The role with one seat, and this seat.
    pub single: Option<(String, SeatId)>,
    pub groups: u16,
    pub words_saved: bool,
}

pub enum Answered {
    Opened(Opened),
    Act(Reply, Arc<Loaded>),
    View(Box<Output>),
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum Error {
    #[error("Not saved. Run the same command again.")]
    NotSaved,
    #[error("The store is not available. Run hall serve.")]
    Offline,
    #[error("The hall is busy. Run the same command again.")]
    Busy,
    #[error("This talk has damaged rows. Run hall verify.")]
    Damaged,
    #[error("A newer hall wrote this talk.")]
    Newer,
    #[error("Not saved: {0} contains a seat or lead word. Remove it and send the request again.")]
    Word(Field),
    #[error("Not saved: {0} contains an act code. Remove it and send the request again.")]
    ActCode(Field),
    #[error(transparent)]
    Secret(#[from] text::SecretRefusal),
    #[error("Not saved: the disk is nearly full. Free space and run the same command again.")]
    Disk,
    #[error("Nothing shown: the disk is nearly full.")]
    NotShown,
    #[error("Stop not saved. Free disk space and run hall stop again.")]
    StopNotSaved,
    #[error("This talk can not take new acts. Run hall stop again.")]
    Frozen,
    #[error("This question is already open as {}. Run hall watch {} or use --again.", .0.as_str(), .0.as_str())]
    Duplicate(TalkId),
    #[error("Use a terminal or give the lead word for this talk. Talk: {}.", .0.as_str())]
    NeedsControl(TalkId),
    #[error(transparent)]
    Format(#[from] FormatError),
    #[error("The hall already has 200 open talks. Run hall watch.")]
    Full,
    #[error("The request is not valid. Run hall watch.")]
    Input,
    #[error("No such talk. Run hall watch.")]
    NoTalk,
}

impl Error {
    pub fn exit(&self) -> u8 {
        match self {
            Self::Input
            | Self::NoTalk
            | Self::Word(_)
            | Self::ActCode(_)
            | Self::Secret(_)
            | Self::Format(_) => 2,
            Self::Duplicate(_) | Self::Full => 3,
            _ => 5,
        }
    }
}

/// Why a talk does not replay.
pub fn unreadable(error: &store::Error) -> Error {
    match error {
        store::Error::NewerTalk => Error::Newer,
        _ => Error::Damaged,
    }
}

pub type Response = Result<Answered, Error>;

#[derive(Clone)]
pub struct Active {
    pub saved: Arc<Loaded>,
    pub anchor: Instant,
    pub frozen: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Ends {
    Step,
    Talk,
}

impl Active {
    pub fn elapsed(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.anchor)
    }

    pub fn remaining(&self, now: Instant) -> Option<(Duration, Ends)> {
        if self.frozen || self.saved.ended {
            return None;
        }
        let (_, plan) = self.saved.talk.current(MAIN)?;
        let (used, run) = self.saved.talk.time_used(MAIN)?;
        let limit = self.saved.talk.roster()?.run_limit;
        let step = plan.limit.saturating_sub(used);
        let talk = limit.saturating_sub(run);
        let (left, ends) = if step <= talk {
            (step, Ends::Step)
        } else {
            (talk, Ends::Talk)
        };
        Some((left.saturating_sub(self.elapsed(now)), ends))
    }
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub open: BTreeMap<TalkId, Active>,
    /// Each open talk that does not replay, with the reason.
    pub unreadable: BTreeMap<TalkId, Error>,
    pub invalid_open: usize,
    pub offline: bool,
}

impl Snapshot {
    pub fn talk(&self, id: &TalkId) -> Result<Option<&Active>, Error> {
        match self.unreadable.get(id) {
            Some(error) => Err(error.clone()),
            None => Ok(self.open.get(id)),
        }
    }

    fn is_full(&self) -> bool {
        self.open.len() + self.unreadable.len() + self.invalid_open >= MAX_OPEN as usize
    }

    fn duplicate(&self, question: &str) -> Option<&TalkId> {
        let question = engine::normal_form(question);
        self.open.iter().find_map(|(id, active)| {
            let talk = &active.saved.talk;
            talk.question()
                .and_then(|n| talk.entry(n))
                .and_then(|row| row.body.as_deref())
                .is_some_and(|text| engine::normal_form(text) == question)
                .then_some(id)
        })
    }
}

struct Job {
    request: Request,
    size: usize,
    reply: Option<oneshot::Sender<Response>>,
    priority: bool,
}

struct Queue {
    send: mpsc::SyncSender<Job>,
    ordinary: usize,
}

type Gate = Mutex<Option<Queue>>;

#[derive(Clone)]
pub struct Writer {
    queue: Arc<Gate>,
    state: watch::Receiver<Arc<Snapshot>>,
}

impl Writer {
    pub fn try_submit(&self, request: Request) -> Result<oneshot::Receiver<Response>, Error> {
        let size = request.size()?;
        let priority = matches!(
            &request,
            Request::Talk {
                call: Call::Stop { .. } | Call::Order { .. },
                ..
            }
        );
        let (reply, receive) = oneshot::channel();
        let mut gate = self.queue.lock().map_err(|_| Error::Offline)?;
        let queue = gate.as_mut().ok_or(Error::Offline)?;
        if !priority && queue.ordinary == QUEUE - RESERVED {
            return Err(Error::Busy);
        }
        queue
            .send
            .try_send(Job {
                request,
                size,
                reply: Some(reply),
                priority,
            })
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => Error::Busy,
                mpsc::TrySendError::Disconnected(_) => Error::Offline,
            })?;
        queue.ordinary += usize::from(!priority);
        Ok(receive)
    }

    pub fn subscribe(&self) -> watch::Receiver<Arc<Snapshot>> {
        self.state.clone()
    }

    pub fn shutdown(&self) {
        if let Ok(mut gate) = self.queue.lock() {
            gate.take();
        }
    }
}

pub struct Clock {
    pub awake: Box<dyn Fn() -> Instant + Send>,
    pub wall: Box<dyn Fn() -> SystemTime + Send>,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            awake: Box::new(Instant::now),
            wall: Box::new(SystemTime::now),
        }
    }
}

type FreeSpace = fn(&Path) -> io::Result<u64>;

pub fn free_space(home: &Path) -> io::Result<u64> {
    let stat = rustix::fs::statvfs(home).map_err(io::Error::from)?;
    free_bytes(&stat)
}

fn free_bytes(stat: &rustix::fs::StatVfs) -> io::Result<u64> {
    stat.f_bavail
        .checked_mul(stat.f_frsize)
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

#[cfg(debug_assertions)]
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum CommitStage {
    BeforeCommit,
    AfterCommit,
    BeforeAnswer,
}

#[derive(Default)]
pub struct Hooks {
    #[cfg(debug_assertions)]
    pub commit: Option<Box<dyn FnMut(CommitStage) -> bool + Send>>,
}

#[derive(Debug, Error)]
#[error("{0}")]
pub struct Failure(&'static str);

impl From<store::Error> for Failure {
    fn from(error: store::Error) -> Self {
        Self(match error {
            store::Error::Private(_) => {
                "The writer could not open a private store. Run hall serve."
            }
            store::Error::Io(_) => "The writer could not read the store files. Run hall serve.",
            store::Error::Sql(_) => "The writer could not use the database. Run hall verify.",
            store::Error::Newer => "The writer found a newer store. Update hall.",
            store::Error::Schema => "The writer found an unknown store. Check HALL_HOME.",
            store::Error::Journal => "The writer could not use the WAL. Run hall verify.",
            store::Error::Checkpoint => "The store could not finish a checkpoint. Run hall verify.",
            store::Error::Damage | store::Error::NewerTalk => {
                "The writer could not replay a saved talk. Run hall verify."
            }
            store::Error::Random => "The writer could not get random bytes. Run hall serve.",
        })
    }
}

#[cfg(test)]
pub fn start_for_test(
    home: PathBuf,
    owner: u32,
    clock: Clock,
    disk: FreeSpace,
    hooks: Hooks,
) -> Result<(Writer, JoinHandle<Result<(), Failure>>), store::Error> {
    let store = Store::open(&home, owner)?;
    start(home, owner, store, clock, disk, hooks)
}

pub fn start(
    home: PathBuf,
    owner: u32,
    store: Store,
    clock: Clock,
    disk: FreeSpace,
    hooks: Hooks,
) -> Result<(Writer, JoinHandle<Result<(), Failure>>), store::Error> {
    let session = Session::load(home, owner, store, clock, disk, hooks)?;
    let (notify, state) = watch::channel(Arc::new(session.state.clone()));
    let (send, receive) = mpsc::sync_channel(QUEUE);
    let queue = Arc::new(Mutex::new(Some(Queue { send, ordinary: 0 })));
    let gate = Arc::downgrade(&queue);
    let thread = thread::Builder::new()
        .name("hall writer".into())
        .spawn(move || run(session, notify, receive, gate))?;
    Ok((Writer { queue, state }, thread))
}

fn received(job: &Job, gate: &Weak<Gate>) {
    if !job.priority
        && let Some(gate) = gate.upgrade()
        && let Ok(mut gate) = gate.lock()
        && let Some(queue) = gate.as_mut()
    {
        queue.ordinary -= 1;
    }
}

fn run(
    mut session: Session,
    notify: watch::Sender<Arc<Snapshot>>,
    receive: mpsc::Receiver<Job>,
    gate: Weak<Gate>,
) -> Result<(), Failure> {
    let mut carry = None;
    let mut retry = BTreeMap::new();
    loop {
        let now = (session.clock.awake)();
        let (mut jobs, next) = timers(&session.state, &retry, now);
        let drained = take_batch(
            &mut jobs,
            &receive,
            &gate,
            &mut carry,
            next.unwrap_or(MAX_WAIT).min(MAX_WAIT),
        );
        if jobs.is_empty() {
            if drained {
                break;
            }
            continue;
        }
        let result = session.process(&jobs);
        let answers = match result {
            Ok((answers, _, changed)) => {
                record_timer_retries(&session.state, &jobs, &mut retry, (session.clock.awake)());
                if changed {
                    notify.send_replace(Arc::new(session.state.clone()));
                }
                answers
            }
            Err(error) => {
                if let Some(gate) = gate.upgrade()
                    && let Ok(mut gate) = gate.lock()
                {
                    gate.take();
                }
                session.state.offline = true;
                notify.send_replace(Arc::new(session.state.clone()));
                for job in jobs
                    .into_iter()
                    .chain(carry)
                    .chain(receive.try_iter().take(QUEUE))
                {
                    answer(job.reply, Err(Error::Offline));
                }
                return Err(error.into());
            }
        };
        #[cfg(debug_assertions)]
        session.stage(CommitStage::BeforeAnswer);
        for (job, value) in jobs.into_iter().zip(answers) {
            answer(job.reply, value);
        }
        if drained && carry.is_none() {
            break;
        }
    }
    session.state.offline = true;
    notify.send_replace(Arc::new(session.state));
    Ok(())
}

fn answer(send: Option<oneshot::Sender<Response>>, value: Response) {
    if let Some(send) = send {
        drop(send.send(value));
    }
}

fn record_timer_retries(
    state: &Snapshot,
    jobs: &[Job],
    retry: &mut BTreeMap<TalkId, Instant>,
    now: Instant,
) {
    let due = |id: &TalkId| {
        state
            .open
            .get(id)
            .and_then(|a| a.remaining(now))
            .is_some_and(|(left, _)| left.is_zero())
    };
    retry.retain(|id, _| due(id));
    for job in jobs {
        if let Request::Talk {
            id,
            call: Call::Limit,
        } = &job.request
            && due(id)
        {
            retry.insert(id.clone(), now);
        }
    }
}

fn timers(
    state: &Snapshot,
    retry: &BTreeMap<TalkId, Instant>,
    now: Instant,
) -> (Vec<Job>, Option<Duration>) {
    let mut jobs = Vec::new();
    let mut wait = None;
    for (id, active) in &state.open {
        let left = active.remaining(now).map(|(left, _)| {
            left.max(retry.get(id).map_or(Duration::ZERO, |at| {
                RETRY.saturating_sub(now.saturating_duration_since(*at))
            }))
        });
        match left {
            Some(left) if left.is_zero() => jobs.push(Job {
                request: Request::Talk {
                    id: id.clone(),
                    call: Call::Limit,
                },
                size: 0,
                reply: None,
                priority: true,
            }),
            Some(left) => wait = Some(wait.map_or(left, |other: Duration| other.min(left))),
            None => (),
        }
    }
    (jobs, wait)
}

fn take_batch(
    jobs: &mut Vec<Job>,
    receive: &mpsc::Receiver<Job>,
    gate: &Weak<Gate>,
    carry: &mut Option<Job>,
    wait: Duration,
) -> bool {
    let mut bytes = 0;
    for _ in jobs.len()..MAX_BATCH {
        let job = if let Some(job) = carry.take() {
            job
        } else if jobs.is_empty() {
            match receive.recv_timeout(wait) {
                Ok(job) => {
                    received(&job, gate);
                    job
                }
                Err(mpsc::RecvTimeoutError::Timeout) => return false,
                Err(mpsc::RecvTimeoutError::Disconnected) => return true,
            }
        } else {
            match receive.try_recv() {
                Ok(job) => {
                    received(&job, gate);
                    job
                }
                Err(mpsc::TryRecvError::Empty) => return false,
                Err(mpsc::TryRecvError::Disconnected) => return true,
            }
        };
        if bytes + job.size > MAX_BYTES {
            *carry = Some(job);
            break;
        }
        bytes += job.size;
        jobs.push(job);
    }
    false
}

const MAX_ENDED_TALKS: usize = 32;
const MAX_ENDED_ROWS: usize = 100_000;

#[derive(Clone, Default)]
struct Ended {
    talks: VecDeque<(Arc<Loaded>, usize)>,
    rows: usize,
}

impl Ended {
    fn get(&self, id: &TalkId) -> Option<Arc<Loaded>> {
        self.talks
            .iter()
            .find(|(saved, _)| saved.talk.id() == id)
            .map(|(saved, _)| saved.clone())
    }

    fn remove(&mut self, id: &TalkId) {
        if let Some(index) = self
            .talks
            .iter()
            .position(|(saved, _)| saved.talk.id() == id)
            && let Some((_, rows)) = self.talks.remove(index)
        {
            self.rows -= rows;
        }
    }

    fn remember(&mut self, saved: &Arc<Loaded>) {
        if saved.ended
            && let Some(last) = saved.talk.entries().next_back()
            && let Ok(rows) = usize::try_from(last.n.get())
        {
            self.insert(saved, rows);
        }
    }

    fn insert(&mut self, saved: &Arc<Loaded>, rows: usize) {
        if rows > MAX_ENDED_ROWS {
            self.remove(saved.talk.id());
            return;
        }
        if let Some(entry) = self
            .talks
            .iter_mut()
            .find(|(old, _)| old.talk.id() == saved.talk.id())
        {
            self.rows -= entry.1;
            *entry = (saved.clone(), rows);
        } else {
            self.talks.push_back((saved.clone(), rows));
        }
        self.rows += rows;
        for _ in 0..=MAX_ENDED_TALKS {
            if self.talks.len() <= MAX_ENDED_TALKS && self.rows <= MAX_ENDED_ROWS {
                break;
            }
            if let Some((_, count)) = self.talks.pop_front() {
                self.rows -= count;
            }
        }
    }
}

struct Session {
    home: PathBuf,
    owner: u32,
    store: Option<Store>,
    state: Snapshot,
    ended: Ended,
    clock: Clock,
    disk: FreeSpace,
    #[cfg(debug_assertions)]
    hooks: Hooks,
    #[cfg(test)]
    replays: std::cell::Cell<usize>,
}

struct Work {
    active: Active,
    drafts: Vec<Planned>,
    reply: Candidate,
    new: bool,
}

enum Candidate {
    Act(Reply),
    View(Box<Output>),
    Open {
        entry: EntryNo,
        families: Vec<(String, u16)>,
        new: bool,
    },
}

struct Pending {
    active: Active,
    reply: Candidate,
    expected: Option<Saved>,
    stop: bool,
}

impl Session {
    fn load(
        home: PathBuf,
        owner: u32,
        store: Store,
        clock: Clock,
        disk: FreeSpace,
        hooks: Hooks,
    ) -> Result<Self, store::Error> {
        #[cfg(not(debug_assertions))]
        let Hooks {} = hooks;
        let ids = store::open_ids(&store.db, MAX_OPEN + 1)?;
        if ids.len() > MAX_OPEN as usize {
            return Err(store::Error::Damage);
        }
        clean_words_stages(&home, owner)?;
        let mut state = Snapshot::default();
        for id in ids {
            let Some(id) = id else {
                state.invalid_open += 1;
                continue;
            };
            match store.replay(&id) {
                Ok(Some(saved)) => {
                    drop(write_words(&home, owner, &saved));
                    state.open.insert(
                        id,
                        Active {
                            saved: Arc::new(saved),
                            anchor: (clock.awake)(),
                            frozen: false,
                        },
                    );
                }
                Ok(None) => {
                    state.unreadable.insert(id, Error::Damaged);
                }
                Err(error) => {
                    state.unreadable.insert(id, unreadable(&error));
                }
            }
        }
        Ok(Self {
            home,
            owner,
            store: Some(store),
            state,
            ended: Ended::default(),
            clock,
            disk,
            #[cfg(debug_assertions)]
            hooks,
            #[cfg(test)]
            replays: std::cell::Cell::new(0),
        })
    }

    #[cfg(debug_assertions)]
    fn stage(&mut self, stage: CommitStage) -> bool {
        self.hooks.commit.as_mut().is_some_and(|hook| hook(stage))
    }

    fn process(&mut self, jobs: &[Job]) -> Result<(Vec<Response>, bool, bool), store::Error> {
        let mut store = self.store.take().ok_or(store::Error::Damage)?;
        let mut projected = self.state.clone();
        // Keep the new cache apart from the committed cache until the batch commits.
        let mut ended = self.ended.clone();
        let mut touched = BTreeMap::new();
        let mut failed_stops = BTreeSet::new();
        let mut pending = Vec::with_capacity(jobs.len());
        let mut changed = false;
        let low = (self.disk)(&self.home).map_or(true, |bytes| bytes < MIN_DISK);
        let committed = match store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
        {
            Ok(mut tx) => {
                let mut abort = false;
                for job in jobs {
                    // A full disk can make SQLite roll back the outer transaction.
                    if abort || tx.is_autocommit() {
                        pending.push(self.unsaved(&job.request, &mut failed_stops));
                        continue;
                    }
                    let value = self
                        .prepare(&tx, &projected, &mut ended, &job.request, low)
                        .and_then(|work| {
                            let Some(first) = work.drafts.first() else {
                                return Ok(pending_answer(work, false));
                            };
                            let id = work.active.saved.talk.id().clone();
                            let is_stop = work
                                .drafts
                                .iter()
                                .any(|row| matches!(row.draft.row.action, Action::Stop(_)));
                            // A repeated receipt can name a row from an earlier batch.
                            touched.entry(id.clone()).or_insert(first.n);
                            let saved = save(&mut tx, &work);
                            abort = saved.is_err();
                            if !matches!(saved, Ok(true)) {
                                if is_stop {
                                    if let Some(active) = projected.open.get_mut(&id) {
                                        active.frozen = true;
                                    }
                                    failed_stops.insert(id);
                                    return Err(Error::StopNotSaved);
                                }
                                return Err(Error::NotSaved);
                            }
                            changed = true;
                            ended.remember(&work.active.saved);
                            set_active(&mut projected, &id, Some(work.active.clone()));
                            Ok(pending_answer(work, is_stop))
                        });
                    pending.push(value);
                }
                #[cfg(debug_assertions)]
                let fail = abort || tx.is_autocommit() || self.stage(CommitStage::BeforeCommit);
                #[cfg(not(debug_assertions))]
                let fail = abort || tx.is_autocommit();
                if fail {
                    drop(tx);
                    false
                } else {
                    let ok = tx.commit().is_ok();
                    #[cfg(debug_assertions)]
                    let ok = ok && !self.stage(CommitStage::AfterCommit);
                    ok
                }
            }
            Err(_) => {
                for job in jobs {
                    pending.push(self.unsaved(&job.request, &mut failed_stops));
                }
                false
            }
        };
        let replies = if committed {
            self.state = projected;
            self.ended = ended;
            pending
                .into_iter()
                .map(|p| p.and_then(|p| deliver(&self.home, self.owner, p.active, p.reply)))
                .collect()
        } else {
            for id in touched.keys() {
                self.ended.remove(id);
            }
            drop(store);
            store = Store::reopen(&self.home, self.owner)?;
            changed = false;
            let mut state = self.state.clone();
            let mut recovered = BTreeMap::new();
            let mut saved_rows = false;
            for (id, first) in &touched {
                let old = self.state.open.get(id);
                let active = match store.replay(id) {
                    Ok(Some(saved)) => {
                        saved_rows |= saved.talk.entry(*first).is_some();
                        let projected = projected.open.get(id);
                        let same = old.is_some_and(|old| old.saved.talk == saved.talk);
                        changed |= !same && (old.is_some() || !saved.ended);
                        let anchor = if same {
                            old.map(|old| old.anchor)
                        } else {
                            projected.map(|new| new.anchor)
                        };
                        Some(Active {
                            saved: Arc::new(saved),
                            anchor: anchor.unwrap_or_else(|| (self.clock.awake)()),
                            frozen: old.is_some_and(|old| old.frozen),
                        })
                    }
                    Ok(None) if old.is_none() => None,
                    failed => {
                        let error = failed.err().map_or(Error::Damaged, |e| unreadable(&e));
                        changed |= state.unreadable.insert(id.clone(), error).is_none();
                        None
                    }
                };
                if let Some(active) = &active {
                    recovered.insert(id.clone(), active.clone());
                }
                set_active(&mut state, id, active);
            }
            if saved_rows {
                store.checkpoint()?;
            }
            self.state = state;
            pending
                .into_iter()
                .zip(jobs)
                .map(|(p, job)| {
                    let target = match (&p, &job.request) {
                        (Ok(p), _) => Some(p.active.saved.talk.id()),
                        (Err(Error::Secret(_) | Error::Word(_) | Error::ActCode(_)), _) => None,
                        (_, Request::Talk { id, .. }) => Some(id),
                        _ => None,
                    };
                    if let Some(id) = target.filter(|id| touched.contains_key(*id)) {
                        self.state.talk(id)?;
                    }
                    let p = match (p, &job.request) {
                        (Err(Error::Duplicate(_)), Request::Open(open)) => {
                            return Err(self
                                .state
                                .duplicate(&open.question)
                                .map_or(Error::NotSaved, |id| Error::Duplicate(id.clone())));
                        }
                        (Err(Error::Full), _) if !self.state.is_full() => {
                            return Err(Error::NotSaved);
                        }
                        (other, _) => other?,
                    };
                    let id = p.active.saved.talk.id();
                    let active = if touched.contains_key(id) {
                        recovered.get(id)
                    } else {
                        Some(&p.active)
                    };
                    if let (Some(active), Some(expected)) = (active, p.expected.as_ref())
                        && active
                            .saved
                            .talk
                            .entry(expected.n)
                            .is_some_and(|actual| actual == expected)
                    {
                        return deliver(&self.home, self.owner, active.clone(), p.reply);
                    }
                    if p.stop {
                        failed_stops.insert(id.clone());
                        Err(Error::StopNotSaved)
                    } else {
                        Err(Error::NotSaved)
                    }
                })
                .collect()
        };
        for id in failed_stops {
            if let Some(active) = self.state.open.get_mut(&id) {
                active.frozen = true;
                changed = true;
            }
        }
        self.store = Some(store);
        Ok((replies, !committed, changed))
    }

    fn unsaved(
        &self,
        request: &Request,
        failed_stops: &mut BTreeSet<TalkId>,
    ) -> Result<Pending, Error> {
        request.check(None, &self.state)?;
        if let Request::Talk {
            id,
            call: call @ Call::Stop { .. },
        } = request
            && let Some(active) = self.state.open.get(id)
            && let Ok(work) = self.call(active.clone(), call)
        {
            if work
                .drafts
                .iter()
                .any(|row| matches!(row.draft.row.action, Action::Stop(_)))
            {
                failed_stops.insert(id.clone());
                return Err(Error::StopNotSaved);
            }
            return Ok(pending_answer(work, false));
        }
        Err(Error::NotSaved)
    }

    fn prepare(
        &self,
        db: &Connection,
        state: &Snapshot,
        ended: &mut Ended,
        request: &Request,
        low: bool,
    ) -> Result<Work, Error> {
        request.check(Some(db), state)?;
        let work = match request {
            Request::Open(open) => self.open(db, state, ended, open)?,
            Request::Talk { id, call } => {
                let active = self.lookup(db, state, ended, id)?;
                if matches!(call, Call::Show { .. }) && low {
                    return Err(Error::NotShown);
                }
                let work = self.call(active, call)?;
                if work.active.frozen
                    && !matches!(call, Call::Stop { .. })
                    && !work.drafts.is_empty()
                {
                    return Err(Error::Frozen);
                }
                work
            }
        };
        if !work.active.saved.ended
            && !work.drafts.is_empty()
            && !state.open.contains_key(work.active.saved.talk.id())
            && state.is_full()
        {
            return Err(Error::Full);
        }
        if low && work.drafts.iter().any(|p| !permitted(&p.draft.row.action)) {
            return Err(Error::Disk);
        }
        Ok(work)
    }

    fn lookup(
        &self,
        db: &Connection,
        state: &Snapshot,
        ended: &mut Ended,
        id: &TalkId,
    ) -> Result<Active, Error> {
        if let Some(active) = state.talk(id)? {
            return Ok(active.clone());
        }
        let saved = if let Some(saved) = ended.get(id) {
            saved
        } else {
            #[cfg(test)]
            self.replays.set(self.replays.get() + 1);
            let saved = Arc::new(
                store::replay(db, id)
                    .map_err(|error| unreadable(&error))?
                    .ok_or(Error::NoTalk)?,
            );
            ended.remember(&saved);
            saved
        };
        Ok(Active {
            saved,
            anchor: (self.clock.awake)(),
            frozen: false,
        })
    }

    fn open(
        &self,
        db: &Connection,
        state: &Snapshot,
        ended: &mut Ended,
        open: &NewTalk,
    ) -> Result<Work, Error> {
        let found = store::find_open(db, &open.id).map_err(|_| Error::Damaged)?;
        let new = found.is_none();
        let active = if let Some(id) = found {
            let active = self.lookup(db, state, ended, &id)?;
            let saved = &active.saved.talk;
            let first = saved
                .question()
                .and_then(|id| saved.entry(id))
                .ok_or(Error::Damaged)?;
            if first.row.door == Door::Terminal && open.door != Door::Terminal {
                return Err(Error::NeedsControl(id));
            }
            active
        } else {
            let format = Format::builtin(&open.format)?;
            if !open.again
                && let Some(id) = state.duplicate(&open.question)
            {
                return Err(Error::Duplicate(id.clone()));
            }
            if state.is_full() {
                return Err(Error::Full);
            }
            let id = new_id(db)?;
            let key = store::entropy().map_err(|_| Error::NotSaved)?;
            Active {
                saved: Arc::new(Loaded {
                    talk: Talk::new(id, format),
                    key,
                    ended: false,
                }),
                anchor: (self.clock.awake)(),
                frozen: false,
            }
        };
        let seats = active
            .saved
            .talk
            .roster()
            .map_or(usize::from(open.seats), |r| r.seats.len());
        if !valid_families(&open.families, seats) {
            return Err(Error::Input);
        }
        let options = open.options.iter().map(String::as_str).collect::<Vec<_>>();
        let mut work = self.decide(
            active,
            Input::Open(Open {
                id: open.id.clone(),
                question: &open.question,
                options: &options,
                seats: open.seats,
                width: open.width,
                groups: open.groups,
                ruling: open.ruling,
                stay: open.stay,
                again: open.again,
                door: open.door,
            }),
        )?;
        if let Candidate::Act(Reply::Saved(entry)) = work.reply {
            work.reply = Candidate::Open {
                entry,
                families: open.families.clone(),
                new,
            };
            work.new = new;
        }
        Ok(work)
    }

    fn call(&self, active: Active, call: &Call) -> Result<Work, Error> {
        let input = match call {
            Call::Join { seat, family, door } => Input::Join {
                track: MAIN,
                seat: *seat,
                family: family.as_deref(),
                door: *door,
            },
            Call::Say { code, answer, door } => {
                let head;
                let answer = match answer {
                    Answer::Cli { head: words, body } => {
                        head = words.iter().map(String::as_str).collect::<Vec<_>>();
                        AnswerInput::Cli { head: &head, body }
                    }
                    Answer::Relay(body) => AnswerInput::Relay(body),
                };
                return self.decide(
                    active,
                    Input::Say(Say {
                        code,
                        answer,
                        door: *door,
                    }),
                );
            }
            Call::Order {
                id,
                actor,
                text,
                from,
                retire,
            } => Input::Order(GiveOrder {
                id: id.clone(),
                track: MAIN,
                actor: *actor,
                text,
                from: from.as_deref(),
                retire: *retire,
            }),
            Call::Rule {
                id,
                actor,
                run,
                choice,
                reason,
            } => Input::Rule(Rule {
                id: id.clone(),
                track: MAIN,
                actor: *actor,
                run: *run,
                choice: *choice,
                reason,
            }),
            Call::Stop { id, actor, reason } => Input::Stop(Stop {
                id: id.clone(),
                track: MAIN,
                actor: *actor,
                reason: reason.as_deref(),
            }),
            Call::Silent { seat, actor, at } => Input::Silent(Silent {
                track: MAIN,
                seat: *seat,
                actor: *actor,
                at: *at,
            }),
            Call::Show { seat, door, ask } => return self.show(active, *seat, *door, ask),
            Call::Limit => Input::Limit(MAIN),
        };
        self.decide(active, input)
    }

    fn decide(&self, mut active: Active, input: Input<'_>) -> Result<Work, Error> {
        let now = (self.clock.awake)();
        let at = millis((self.clock.wall)())?;
        let seed = store::entropy().map_err(|_| Error::NotSaved)?;
        let env = Env {
            at,
            seed: &seed,
            key: &active.saved.key,
            since_last: if active.frozen {
                Duration::ZERO
            } else {
                active.elapsed(now)
            },
        };
        let decision =
            engine::decide(&active.saved.talk, input, &env).map_err(|_| Error::Damaged)?;
        if !decision.drafts.is_empty() {
            let mut talk = active.saved.talk.clone();
            for p in &decision.drafts {
                p.apply(&mut talk).map_err(|_| Error::Damaged)?;
            }
            if decision.drafts.iter().any(|p| {
                !matches!(
                    p.draft.row.action,
                    Action::Say {
                        arrival: Arrival::Late,
                        ..
                    }
                )
            }) {
                active.anchor = now;
            }
            let ended = talk.result(MAIN).is_some_and(|r| r.outcome.is_some());
            active.saved = Arc::new(Loaded {
                talk,
                key: active.saved.key,
                ended,
            });
        }
        Ok(Work {
            active,
            drafts: decision.drafts,
            reply: Candidate::Act(decision.reply),
            new: false,
        })
    }

    fn show(&self, active: Active, seat: SeatId, door: Door, ask: &Ask) -> Result<Work, Error> {
        if active.frozen {
            return Err(Error::Frozen);
        }
        let mut work = self.decide(active, Input::Limit(MAIN))?;
        // A seat at its limit costs the one writer no card.
        if let Some(refusal) = work.active.saved.talk.refuse_page(MAIN, seat) {
            work.reply = Candidate::Act(refusal.into());
            return Ok(work);
        }
        let saved = &work.active.saved;
        let seat_word = word(saved.talk.id(), Some(seat), &saved.key);
        let end = format!("w{}", tag(&store::entropy().map_err(|_| Error::NotSaved)?));
        let card = |wait| SeatCard {
            seat,
            key: &saved.key,
            elapsed: work.active.elapsed((self.clock.awake)()),
            wait,
        };
        let cli = |page, wait| CliCard {
            seat: card(wait),
            word: &seat_word,
            end: &end,
            page,
        };
        let request = match *ask {
            Ask::Next { wait, relay: false } => view::Request::CliCard(cli(1, wait)),
            Ask::Next { wait, relay: true } => view::Request::RelayCard(card(wait)),
            Ask::Page { page, wait } => view::Request::ReadPage(cli(page, wait)),
            Ask::Entry(id) => view::Request::ReadEntry(ReadEntry {
                id,
                word: &seat_word,
            }),
        };
        let out = view::render(&saved.talk, MAIN, Viewer::Seat(seat), request)
            .map_err(|_| Error::Damaged)?;
        if let Some(page) = &out.page {
            let shown = self.decide(
                work.active,
                Input::Shown {
                    place: page.place,
                    order: page.order,
                    seat,
                    shown: page.shown.clone(),
                    door,
                },
            )?;
            work.active = shown.active;
            work.drafts.extend(shown.drafts);
            if !matches!(shown.reply, Candidate::Act(Reply::Shown(_))) {
                work.reply = shown.reply;
                return Ok(work);
            }
        }
        work.reply = Candidate::View(Box::new(out));
        Ok(work)
    }
}

fn set_active(state: &mut Snapshot, id: &TalkId, active: Option<Active>) {
    if let Some(active) = active.filter(|a| !a.saved.ended) {
        state.open.insert(id.clone(), active);
    } else {
        state.open.remove(id);
    }
}

fn save(tx: &mut rusqlite::Transaction<'_>, work: &Work) -> Result<bool, rusqlite::Error> {
    let mut sp = tx.savepoint()?;
    let saved = append(&sp, work).is_ok();
    if !saved {
        sp.rollback()?;
    }
    sp.commit()?;
    Ok(saved)
}

fn append(db: &Connection, work: &Work) -> Result<(), store::Error> {
    let talk = &work.active.saved.talk;
    let mut sum = if work.new {
        store::insert_talk(db, talk, &work.active.saved.key)?
    } else {
        store::follow(db, talk.id())?
    };
    for p in &work.drafts {
        sum = store::append(db, p, &sum)?;
    }
    Ok(())
}

fn pending_answer(work: Work, stop: bool) -> Pending {
    let number = match &work.reply {
        Candidate::Act(Reply::Saved(n) | Reply::Late(n) | Reply::Joined(n) | Reply::Shown(n)) => {
            Some(*n)
        }
        Candidate::Act(Reply::Ordered { entry, .. } | Reply::InForce { entry, .. })
        | Candidate::Open { entry, .. } => Some(*entry),
        Candidate::View(_) => work.drafts.last().map(|row| row.n),
        _ => None,
    };
    let expected = number
        .and_then(|n| work.active.saved.talk.entry(n))
        .cloned();
    Pending {
        active: work.active,
        reply: work.reply,
        expected,
        stop,
    }
}

fn deliver(home: &Path, owner: u32, active: Active, reply: Candidate) -> Response {
    match reply {
        Candidate::Act(value) => Ok(Answered::Act(value, active.saved)),
        Candidate::View(value) => Ok(Answered::View(value)),
        Candidate::Open {
            entry,
            families,
            new,
        } => {
            let saved = active.saved;
            let id = saved.talk.id().clone();
            let roster = saved.talk.roster().ok_or(Error::Damaged)?;
            let names = families
                .into_iter()
                .flat_map(|(name, count)| std::iter::repeat_n(name, usize::from(count)));
            let mut names = names.map(Some).chain(std::iter::repeat(None));
            let seats = roster
                .seats
                .iter()
                .map(|&s| (s, word(&id, Some(s), &saved.key), names.next().flatten()))
                .collect();
            let groups = roster.groups;
            let lead = word(&id, None, &saved.key);
            let extent = saved.talk.extent().ok_or(Error::Damaged)?;
            let single = saved.talk.single();
            let single = single.map(|(role, seat)| (role.to_owned(), seat));
            let words_saved = write_words(home, owner, &saved).is_ok();
            Ok(Answered::Opened(Opened {
                id,
                entry,
                lead,
                seats,
                extent,
                new,
                single,
                groups,
                words_saved,
            }))
        }
    }
}

pub fn words_path(home: &Path, id: &TalkId) -> PathBuf {
    home.join(format!("{}.words", id.as_str()))
}

fn write_words(home: &Path, owner: u32, saved: &Loaded) -> Result<(), store::Error> {
    let talk = &saved.talk;
    let path = words_path(home, talk.id());
    host::check_store_path(&path, false, owner)?;
    let stage = home.join(format!("{WORDS_STAGE}{}", tag(&store::entropy()?)));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&stage)?;
    let result = (|| {
        host::check_store_path(&stage, false, owner)?;
        writeln!(file, "lead {}", word(talk.id(), None, &saved.key))?;
        let roster = talk.roster().ok_or(store::Error::Damage)?;
        for &seat in &roster.seats {
            writeln!(file, "{seat} {}", word(talk.id(), Some(seat), &saved.key))?;
        }
        file.sync_all()?;
        host::check_store_path(&path, false, owner)?;
        fs::rename(&stage, path)?;
        File::open(home)?.sync_all()?;
        Ok(())
    })();
    if result.is_err()
        && let Err(error) = fs::remove_file(&stage)
        && error.kind() != io::ErrorKind::NotFound
    {
        return Err(error.into());
    }
    result
}

fn clean_words_stages(home: &Path, owner: u32) -> Result<(), store::Error> {
    for entry in fs::read_dir(home)?.take(CLEANUP_LIMIT) {
        let entry = entry?;
        let name = entry.file_name();
        let matches = name
            .to_str()
            .and_then(|name| name.strip_prefix(WORDS_STAGE))
            .is_some_and(|tag| tag.len() == 8 && tag.bytes().all(|b| TAG_ALPHABET.contains(&b)));
        if matches
            && let Ok(true) = host::check_store_path(&entry.path(), false, owner)
            && let Err(error) = fs::remove_file(entry.path())
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(error.into());
        }
    }
    Ok(())
}

fn new_id(db: &Connection) -> Result<TalkId, Error> {
    for _ in 0..8 {
        let signs = tag(&store::entropy().map_err(|_| Error::NotSaved)?);
        let id = TalkId::parse(&format!("t{}", &signs[..4])).ok_or(Error::NotSaved)?;
        if !store::exists(db, &id).map_err(|_| Error::NotSaved)? {
            return Ok(id);
        }
    }
    Err(Error::NotSaved)
}

fn permitted(action: &Action) -> bool {
    matches!(action, Action::Stop(_) | Action::Order(_) | Action::Close)
        || matches!(action, Action::Record { kind } if kind == "start" || kind == "result")
}

fn millis(wall: SystemTime) -> Result<i64, Error> {
    let value = match wall.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i128,
        Err(e) => -(e.duration().as_millis() as i128),
    };
    i64::try_from(value).map_err(|_| Error::NotSaved)
}

fn valid_families(families: &[(String, u16)], seats: usize) -> bool {
    families.iter().all(|(name, n)| {
        *n > 0
            && !name.is_empty()
            && name.len() <= 64
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    }) && families.iter().map(|(_, n)| usize::from(*n)).sum::<usize>() <= seats
}

pub fn open_fields<'a>(
    id: &'a str,
    format: &'a str,
    question: &'a str,
    options: &'a [String],
    families: &'a [(String, u16)],
) -> Vec<(Field, &'a str)> {
    let line = [
        (Field::Format, format),
        (Field::Question, question),
        (Field::AnswerHead, id),
    ];
    line.into_iter()
        .chain(
            options
                .iter()
                .enumerate()
                .map(|(i, s)| (Field::Option(i + 1), s.as_str())),
        )
        .chain(
            families
                .iter()
                .map(|(name, _)| (Field::Family, name.as_str())),
        )
        .collect()
}

impl Request {
    fn fields(&self) -> Vec<(Field, &str)> {
        match self {
            Self::Open(open) => open_fields(
                open.id.as_str(),
                &open.format,
                &open.question,
                &open.options,
                &open.families,
            ),
            Self::Talk { call, .. } => match call {
                Call::Join { family, .. } => {
                    family.iter().map(|s| (Field::Family, s.as_str())).collect()
                }
                Call::Say { answer, .. } => {
                    let mut fields = Vec::new();
                    match answer {
                        Answer::Relay(s) => fields.push((Field::Answer, s.as_str())),
                        Answer::Cli { head, body } => {
                            fields.extend(head.iter().map(|s| (Field::AnswerHead, s.as_str())));
                            fields.push((Field::Answer, body));
                        }
                    }
                    fields
                }
                Call::Order { id, text, from, .. } => [
                    (Field::AnswerHead, id.as_str()),
                    (Field::Order, text.as_str()),
                ]
                .into_iter()
                .chain(from.iter().map(|s| (Field::Order, s.as_str())))
                .collect(),
                Call::Rule { id, reason, .. } => {
                    vec![(Field::AnswerHead, id.as_str()), (Field::Reason, reason)]
                }
                Call::Stop { id, reason, .. } => [(Field::AnswerHead, id.as_str())]
                    .into_iter()
                    .chain(reason.iter().map(|s| (Field::Reason, s.as_str())))
                    .collect(),
                Call::Silent { .. } | Call::Show { .. } | Call::Limit => Vec::new(),
            },
        }
    }

    fn size(&self) -> Result<usize, Error> {
        match self {
            Self::Open(open) if !open.families.is_empty() => {
                let max = MAX_FAMILIES.as_ref().copied().map_err(Clone::clone)?;
                if open.families.len() > max {
                    return Err(Error::Input);
                }
            }
            Self::Talk { id, call }
                if id.as_str().len() > 160
                    || matches!(call, Call::Say { answer: Answer::Cli { head, .. }, .. } if head.len() > 128) =>
            {
                return Err(Error::Input);
            }
            _ => (),
        }
        let bytes = self
            .code()
            .into_iter()
            .chain(self.fields().into_iter().map(|(_, s)| s))
            .try_fold(256usize, |total, s| {
                total
                    .checked_add(32)?
                    .checked_add(s.len())
                    .filter(|&n| n <= MAX_REQUEST)
            })
            .ok_or(Error::Input)?;
        Ok(bytes)
    }

    fn code(&self) -> Option<&str> {
        match self {
            Self::Talk {
                call: Call::Say { code, .. },
                ..
            } => Some(code),
            _ => None,
        }
    }

    fn check(&self, db: Option<&Connection>, state: &Snapshot) -> Result<(), Error> {
        self.size()?;
        check_fields(&self.fields(), self.code(), state, db)
    }
}

pub fn check_text(
    fields: &[(Field, &str)],
    code: Option<&str>,
    state: &Snapshot,
) -> Result<(), Error> {
    check_fields(fields, code, state, None)
}

fn check_fields(
    fields: &[(Field, &str)],
    code: Option<&str>,
    state: &Snapshot,
    db: Option<&Connection>,
) -> Result<(), Error> {
    let input = code.map(|code| (Field::AnswerHead, code));
    text::check_secrets(input.into_iter().chain(fields.iter().copied()))?;
    let mut keys = BTreeMap::new();
    for (field, value, allow_code) in input
        .into_iter()
        .map(|(f, v)| (f, v, true))
        .chain(fields.iter().map(|&(f, v)| (f, v, false)))
    {
        let value = value.to_ascii_lowercase();
        for (id, form, rest) in forms(&value) {
            let seat = match form {
                Form::Word(seat) => seat,
                Form::Act if allow_code => continue,
                Form::Act => return Err(Error::ActCode(field)),
            };
            let key = if let Some(active) = state.open.get(&id) {
                if seat.is_some_and(|seat| {
                    active
                        .saved
                        .talk
                        .roster()
                        .is_none_or(|r| !r.seats.contains(&seat))
                }) {
                    continue;
                }
                Some(active.saved.key)
            } else if let Some(db) = db {
                if let Some(key) = keys.get(&id) {
                    *key
                } else {
                    if keys.len() == 32 {
                        return Err(Error::Input);
                    }
                    let key = store::talk_key(db, &id).map_err(|_| Error::Damaged)?;
                    keys.insert(id.clone(), key);
                    key
                }
            } else {
                None
            };
            if key.is_some_and(|key| rest.starts_with(&word(&id, seat, &key))) {
                return Err(Error::Word(field));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
