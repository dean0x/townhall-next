//! The durable log. Only the writer opens it for changes.

use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use hall_core::engine::Planned;
use hall_core::entry::{
    Action, Arrival, Data, Door, Entry, EntryNo, PartKey, Place, RequestId, Row, SeatId, TalkId,
    TrackId,
};
use hall_core::format::Format;
use hall_core::integrity::{body_sum, format_sum, row_sum, talk_sum};
use hall_core::talk::{self, MAIN, MOST_BYTES, MOST_ROWS, Payload, RULES, Talk};
use rusqlite::{Connection, OpenFlags as Flags, OptionalExtension, config::DbConfig, params};
use thiserror::Error;

use crate::host;

const NAME: &str = "hall.db";
const STAGE: &str = ".hall.db.stage";
const VERSION: i64 = 1;
const MAX_ROWS: i64 = MOST_ROWS as i64;
const MAX_FIELD: usize = MOST_BYTES;
const MAX_SQL_FIELD: i32 = 1024 * 1024;
const FLAGS: Flags = Flags::SQLITE_OPEN_NOFOLLOW.union(Flags::SQLITE_OPEN_NO_MUTEX);
const READ: Flags = FLAGS.union(Flags::SQLITE_OPEN_READ_ONLY);
const WRITE: Flags = FLAGS.union(Flags::SQLITE_OPEN_READ_WRITE);
const SCHEMA: &str = "
CREATE TABLE format (sum BLOB NOT NULL PRIMARY KEY, bytes BLOB NOT NULL) STRICT, WITHOUT ROWID;
CREATE TABLE talk (
    id TEXT NOT NULL PRIMARY KEY, format_sum BLOB NOT NULL REFERENCES format(sum),
    rules INTEGER NOT NULL, key BLOB NOT NULL, ended INTEGER NOT NULL CHECK(ended IN (0, 1)),
    tail_n INTEGER NOT NULL, tail_sum BLOB NOT NULL
) STRICT, WITHOUT ROWID;
CREATE TABLE entry (
    talk TEXT NOT NULL REFERENCES talk(id), n INTEGER NOT NULL,
    run INTEGER NOT NULL, ord INTEGER NOT NULL, step INTEGER NOT NULL, lap INTEGER NOT NULL,
    panel INTEGER NOT NULL, grp INTEGER NOT NULL, seat INTEGER NOT NULL, slot TEXT NOT NULL,
    rev INTEGER NOT NULL, part INTEGER NOT NULL, act TEXT NOT NULL, kind TEXT NOT NULL,
    late INTEGER NOT NULL, at INTEGER NOT NULL, used INTEGER NOT NULL, door TEXT NOT NULL,
    rid TEXT NOT NULL, hash BLOB NOT NULL, sum BLOB NOT NULL, data BLOB NOT NULL,
    PRIMARY KEY(talk, n)
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX one_close ON entry(talk, run, step, lap, panel, grp) WHERE act = 'close';
CREATE UNIQUE INDEX one_act ON entry(talk, run, step, lap, panel, grp, seat, slot, rev, part) WHERE act = 'say';
CREATE UNIQUE INDEX one_call ON entry(talk, rid) WHERE rid <> '';
CREATE UNIQUE INDEX one_open ON entry(rid) WHERE act = 'open';
CREATE INDEX open_talk ON talk(id) WHERE ended = 0;
CREATE TABLE body (
    talk TEXT NOT NULL, n INTEGER NOT NULL, salt BLOB NOT NULL, text TEXT NOT NULL,
    PRIMARY KEY(talk, n), FOREIGN KEY(talk, n) REFERENCES entry(talk, n)
) STRICT, WITHOUT ROWID;";

#[derive(Debug, Error)]
pub enum Error {
    #[error(transparent)]
    Private(#[from] host::Error),
    #[error("The store is not available. Run hall serve.")]
    Io(#[from] io::Error),
    #[error("The store is not available. Run hall verify.")]
    Sql(#[from] rusqlite::Error),
    #[error("This store needs a newer hall. Update hall before you start it.")]
    Newer,
    #[error("Unknown store. Use a different HALL_HOME.")]
    Schema,
    #[error("The store is not in WAL mode. Run hall verify.")]
    Journal,
    #[error("The store could not finish a checkpoint. Run hall verify.")]
    Checkpoint,
    #[error("This talk has damaged rows. Run hall verify.")]
    Damage,
    #[error("A newer hall wrote this talk.")]
    NewerTalk,
    #[error("The hall could not get random bytes. Run the same command again.")]
    Random,
}

pub struct Store {
    pub(crate) db: Connection,
}

pub struct Loaded {
    pub talk: Talk,
    pub key: [u8; 32],
    pub ended: bool,
}

fn path(home: &Path, owner: u32) -> Result<PathBuf, Error> {
    if !host::check_store_path(home, true, owner)? {
        return Err(io::Error::from(io::ErrorKind::NotFound).into());
    }
    Ok(home.canonicalize()?.join(NAME))
}

fn side(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    name.into()
}

fn check_sides(path: &Path, owner: u32) -> Result<(bool, bool), Error> {
    let journal = side(path, "-journal");
    if host::check_store_path(&journal, false, owner)? && fs::metadata(journal)?.len() != 0 {
        return Err(Error::Schema);
    }
    Ok((
        host::check_store_path(&side(path, "-wal"), false, owner)?,
        host::check_store_path(&side(path, "-shm"), false, owner)?,
    ))
}

fn file_state(path: &Path, owner: u32) -> Result<(bool, (bool, bool)), Error> {
    let sides = check_sides(path, owner)?;
    Ok((host::check_store_path(path, false, owner)?, sides))
}

fn configure(db: &Connection) -> Result<(), Error> {
    db.busy_timeout(Duration::from_millis(500))?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY, true)?;
    Ok(())
}

fn read_db(path: &Path, (wal, shm): (bool, bool)) -> Result<Connection, Error> {
    let db = match (wal, shm) {
        // Read an orphaned WAL without creating or changing a shared index.
        (true, false) => Connection::open_with_flags_and_vfs(path, WRITE, "unix-excl")?,
        (true, true) => Connection::open_with_flags(path, READ)?,
        (false, _) => {
            // With no WAL, inspect even a WAL-mode header without making side files.
            let mut uri = String::from("file:");
            for &b in path.as_os_str().as_bytes() {
                write!(uri, "%{b:02X}").map_err(|_| Error::Schema)?;
            }
            uri.push_str("?immutable=1");
            Connection::open_with_flags(uri, READ.union(Flags::SQLITE_OPEN_URI))?
        }
    };
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    configure(&db)?;
    db.pragma_update(None, "query_only", true)?;
    Ok(db)
}

fn schema(db: &Connection) -> Result<Vec<(String, String, String, String)>, Error> {
    let mut query = db.prepare("SELECT type, name, tbl_name, coalesce(sql, '') FROM sqlite_schema ORDER BY type, name LIMIT 10")?;
    Ok(query
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<_, _>>()?)
}

fn inspect(db: &Connection) -> Result<i64, Error> {
    let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    match version {
        0 if schema(db)?.is_empty() => Ok(0),
        VERSION => {
            let template = Connection::open_in_memory()?;
            template.execute_batch(SCHEMA)?;
            if schema(db)? == schema(&template)? {
                Ok(VERSION)
            } else {
                Err(Error::Schema)
            }
        }
        n if n > VERSION => Err(Error::Newer),
        _ => Err(Error::Schema),
    }
}

fn configure_writer(db: &Connection) -> Result<(), Error> {
    configure(db)?;
    let mode: String = db.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
    if mode != "wal" {
        return Err(Error::Journal);
    }
    db.pragma_update(None, "synchronous", "FULL")?;
    db.pragma_update(None, "fullfsync", true)?;
    db.pragma_update(None, "secure_delete", true)?;
    for (name, wanted) in [
        ("synchronous", 2i64),
        ("fullfsync", 1),
        ("secure_delete", 1),
        ("foreign_keys", 1),
    ] {
        if db.pragma_query_value(None, name, |r| r.get::<_, i64>(0))? != wanted {
            return Err(Error::Journal);
        }
    }
    Ok(())
}

fn make_schema(db: &mut Connection) -> Result<(), Error> {
    let tx = db.transaction()?;
    tx.execute_batch(SCHEMA)?;
    tx.pragma_update(None, "user_version", VERSION)?;
    tx.commit()?;
    Ok(())
}

fn install(stage: &Path, path: &Path) -> Result<(), Error> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, stage, CWD, path, RenameFlags::NOREPLACE).map_err(io::Error::from)?;
    Ok(())
}

fn create(home: &Path, path: &Path, owner: u32) -> Result<(), Error> {
    let stage = path.with_file_name(STAGE);
    let parts = [
        side(&stage, "-journal"),
        side(&stage, "-wal"),
        side(&stage, "-shm"),
        stage.clone(),
    ];
    let mut old = Vec::new();
    for file in parts {
        if host::check_store_path(&file, false, owner)? {
            old.push(file);
        }
    }
    for file in old {
        fs::remove_file(file)?;
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&stage)?;
    let mut db = Connection::open_with_flags(&stage, WRITE)?;
    configure_writer(&db)?;
    make_schema(&mut db)?;
    let store = Store { db };
    store.checkpoint()?;
    store.db.close().map_err(|(_, error)| error)?;
    File::open(&stage)?.sync_all()?;
    install(&stage, path)?;
    File::open(home)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
pub type VerifyProbe = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Default)]
pub struct VerifyControl {
    cancelled: Arc<AtomicBool>,
    #[cfg(test)]
    pub probe: Option<VerifyProbe>,
    #[cfg(test)]
    integrity: Arc<AtomicBool>,
}

impl VerifyControl {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    fn check(&self) -> Result<(), Error> {
        if self.cancelled() {
            return Err(io::Error::from(io::ErrorKind::Interrupted).into());
        }
        Ok(())
    }

    fn progress(&self) -> bool {
        #[cfg(test)]
        if self.integrity.load(Ordering::Relaxed)
            && let Some(probe) = &self.probe
        {
            probe();
        }
        self.cancelled()
    }
}

impl Store {
    pub fn initialize(home: &host::Home, _lock: &host::Lock) -> Result<Self, Error> {
        let path = path(home.dir(), home.owner())?;
        let (exists, sides) = file_state(&path, home.owner())?;
        if !exists {
            if sides != (false, false) || side(&path, "-journal").exists() {
                return Err(Error::Schema);
            }
            create(home.dir(), &path, home.owner())?;
        }
        Self::open_writer(home.dir(), home.owner(), true)
    }

    pub fn reopen(home: &Path, owner: u32) -> Result<Self, Error> {
        Self::open_writer(home, owner, false)
    }

    fn open_writer(home: &Path, owner: u32, allow_empty: bool) -> Result<Self, Error> {
        let path = path(home, owner)?;
        let (exists, sides) = file_state(&path, owner)?;
        if !exists {
            return Err(io::Error::from(io::ErrorKind::NotFound).into());
        }
        let version = inspect(&read_db(&path, sides)?)?;
        if version == 0 && !allow_empty {
            return Err(Error::Schema);
        }
        let mut db = Connection::open_with_flags(&path, WRITE)?;
        configure_writer(&db)?;
        if version == 0 {
            make_schema(&mut db)?;
        }
        file_state(&path, owner)?;
        Ok(Self { db })
    }

    #[cfg(test)]
    pub fn open(home: &Path, owner: u32) -> Result<Self, Error> {
        let home = host::Home::new(home, owner)?;
        // Another test can start a program right now. Its copy of the last lock lives until the
        // program runs.
        let mut lock = home.lock()?;
        for _ in 0..200 {
            if lock.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            lock = home.lock()?;
        }
        let lock = lock.ok_or_else(|| io::Error::from(io::ErrorKind::WouldBlock))?;
        Self::initialize(&home, &lock)
    }

    pub fn reader(home: &Path, owner: u32) -> Result<Self, Error> {
        let path = path(home, owner)?;
        let (exists, sides) = file_state(&path, owner)?;
        if !exists {
            return Err(io::Error::from(io::ErrorKind::NotFound).into());
        }
        let db = read_db(&path, sides)?;
        if inspect(&db)? != VERSION {
            return Err(Error::Schema);
        }
        Ok(Self { db })
    }

    pub fn checkpoint(&self) -> Result<(), Error> {
        let (busy, frames, saved) =
            self.db
                .query_row("PRAGMA main.wal_checkpoint(FULL)", [], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                })?;
        if busy != 0 || frames < 0 || saved != frames {
            return Err(Error::Checkpoint);
        }
        Ok(())
    }

    pub fn replay(&self, id: &TalkId) -> Result<Option<Loaded>, Error> {
        let tx = self.db.unchecked_transaction()?;
        replay(&tx, id)
    }

    #[cfg(test)]
    pub fn verify(
        &self,
        id: Option<&TalkId>,
        report: impl FnMut(&str, Result<(), Error>),
    ) -> Result<bool, Error> {
        self.verify_snapshot(id, &VerifyControl::default(), report)
    }

    pub fn verify_cancellable(
        &mut self,
        id: Option<&TalkId>,
        control: &VerifyControl,
        report: impl FnMut(&str, Result<(), Error>),
    ) -> Result<bool, Error> {
        let signal = control.clone();
        let ops = 1_000;
        #[cfg(test)]
        let ops = if control.probe.is_some() { 1 } else { ops };
        self.db
            .progress_handler(ops, Some(move || signal.progress()))?;
        self.verify_snapshot(id, control, report)
    }

    fn verify_snapshot(
        &self,
        id: Option<&TalkId>,
        control: &VerifyControl,
        mut report: impl FnMut(&str, Result<(), Error>),
    ) -> Result<bool, Error> {
        control.check()?;
        let tx = self.db.unchecked_transaction()?;
        if let Some(id) = id {
            let check = match replay(&tx, id) {
                Ok(Some(_)) => Ok(()),
                Ok(None) => match tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM entry WHERE talk=?1) OR EXISTS(SELECT 1 FROM body WHERE talk=?1)",
                    [id.as_str()], |r| r.get::<_, bool>(0),
                ) {
                    Ok(false) => return Ok(false),
                    Ok(true) => Err(Error::Damage),
                    Err(error) => Err(error.into()),
                },
                Err(error) => Err(error),
            };
            control.check()?;
            report(id.as_str(), check);
            return Ok(true);
        }
        let talks = scan_ids(
            &tx,
            "SELECT CAST(id AS BLOB) FROM talk ORDER BY id",
            control,
            |raw| {
                let check = TalkId::parse(raw).ok_or(Error::Damage).and_then(|id| {
                    replay(&tx, &id).and_then(|talk| talk.map(|_| ()).ok_or(Error::Damage))
                });
                report(&hall_core::text::escape(raw), check);
            },
        );
        control.check()?;
        let orphans = scan_ids(
            &tx,
            "SELECT CAST(id AS BLOB) FROM (SELECT e.talk AS id FROM entry e WHERE NOT EXISTS (SELECT 1 FROM talk WHERE id=e.talk) UNION SELECT b.talk FROM body b WHERE NOT EXISTS (SELECT 1 FROM talk WHERE id=b.talk)) ORDER BY 1",
            control,
            |raw| report(&hall_core::text::escape(raw), Err(Error::Damage)),
        );
        control.check()?;
        #[cfg(test)]
        control.integrity.store(true, Ordering::Relaxed);
        let integrity = tx.query_row("PRAGMA integrity_check(20)", [], |r| r.get::<_, String>(0));
        #[cfg(test)]
        control.integrity.store(false, Ordering::Relaxed);
        control.check()?;
        if talks.is_err() || orphans.is_err() || !integrity.is_ok_and(|answer| answer == "ok") {
            return Err(Error::Damage);
        }
        Ok(true)
    }
}

fn scan_ids(
    db: &Connection,
    sql: &str,
    control: &VerifyControl,
    mut report: impl FnMut(&str),
) -> Result<(), Error> {
    let mut select = db.prepare(sql)?;
    let mut rows = select.query([])?;
    for _ in 0..i64::MAX {
        control.check()?;
        let Some(row) = rows.next()? else {
            return Ok(());
        };
        let raw: Vec<u8> = row.get(0)?;
        report(&String::from_utf8_lossy(&raw));
    }
    Err(Error::Damage)
}

pub fn open_ids(db: &Connection, limit: u32) -> Result<Vec<Option<TalkId>>, Error> {
    let mut select =
        db.prepare("SELECT CAST(id AS BLOB) FROM talk WHERE ended = 0 ORDER BY id LIMIT ?1")?;
    let ids = select.query_map([limit], |r| r.get::<_, Vec<u8>>(0))?;
    ids.map(|id| Ok(TalkId::parse(&String::from_utf8_lossy(&id?))))
        .collect()
}

pub fn exists(db: &Connection, id: &TalkId) -> Result<bool, Error> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM talk WHERE id = ?1)",
        [id.as_str()],
        |r| r.get(0),
    )?)
}

pub fn talk_key(db: &Connection, id: &TalkId) -> Result<Option<[u8; 32]>, Error> {
    Ok(db
        .query_row("SELECT key FROM talk WHERE id = ?1", [id.as_str()], |r| {
            r.get(0)
        })
        .optional()?)
}

pub fn find_open(db: &Connection, id: &RequestId) -> Result<Option<TalkId>, Error> {
    let found: Option<String> = db
        .query_row(
            "SELECT talk FROM entry WHERE act = 'open' AND rid = ?1",
            [id.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    found
        .map(|id| TalkId::parse(&id).ok_or(Error::Damage))
        .transpose()
}

pub fn insert_talk(db: &Connection, talk: &Talk, key: &[u8; 32]) -> Result<[u8; 32], Error> {
    let bytes = talk.format().source().as_bytes();
    let format = format_sum(bytes);
    db.execute(
        "INSERT INTO format VALUES (?1, ?2) ON CONFLICT(sum) DO NOTHING",
        params![format, bytes],
    )?;
    let saved: Vec<u8> =
        db.query_row("SELECT bytes FROM format WHERE sum = ?1", [format], |r| {
            r.get(0)
        })?;
    if bytes != saved {
        return Err(Error::Damage);
    }
    let first = talk_sum(talk.id(), &format, talk.rules(), key);
    db.execute(
        "INSERT INTO talk VALUES (?1, ?2, ?3, ?4, 0, 0, ?5)",
        params![talk.id().as_str(), format, talk.rules(), key, first],
    )?;
    Ok(first)
}

pub fn follow(db: &Connection, id: &TalkId) -> Result<[u8; 32], Error> {
    Ok(db.query_row(
        "SELECT tail_sum FROM talk WHERE id=?1",
        [id.as_str()],
        |r| r.get(0),
    )?)
}

pub fn append(db: &Connection, planned: &Planned, previous: &[u8; 32]) -> Result<[u8; 32], Error> {
    let mut row = Fields::encode(planned)?;
    let body = if let Some(text) = &planned.draft.body {
        let salt = entropy()?;
        row.hash = body_sum(&salt, text).into();
        Some((salt, text))
    } else {
        None
    };
    let sum = row.sum(previous);
    row.insert(db, &sum)?;
    if let Some((salt, text)) = body {
        db.execute(
            "INSERT INTO body VALUES (?1, ?2, ?3, ?4)",
            params![row.id, row.n, salt, text],
        )?;
    }
    let ended = match &planned.draft.row.data.value {
        Payload::Result(result) => Some(result.outcome.is_some()),
        Payload::Order(order) if order.restart.is_some() => Some(false),
        _ => None,
    };
    let changed = db.execute("UPDATE talk SET tail_n=?2, tail_sum=?3, ended=coalesce(?4, ended) WHERE id=?1 AND tail_n=?2-1 AND tail_sum=?5",
        params![row.id, row.n, sum, ended, previous])?;
    if changed != 1 {
        return Err(Error::Damage);
    }
    Ok(sum)
}

pub fn entropy<const N: usize>() -> Result<[u8; N], Error> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| Error::Random)?;
    Ok(bytes)
}

pub fn replay(db: &Connection, id: &TalkId) -> Result<Option<Loaded>, Error> {
    let Some((format, key, rules, ended, n, sum)) = db
        .query_row(
            "SELECT format_sum, key, rules, ended, tail_n, tail_sum FROM talk WHERE id=?1",
            [id.as_str()],
            |r| {
                Ok((
                    r.get::<_, [u8; 32]>(0)?,
                    r.get::<_, [u8; 32]>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, bool>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, [u8; 32]>(5)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(None);
    };
    if rules > i64::from(RULES) {
        return Err(Error::NewerTalk);
    }
    let rules = num(rules)?;
    if !(1..=MAX_ROWS).contains(&n) {
        return Err(Error::Damage);
    }
    let bytes: Vec<u8> = db.query_row(
        "SELECT bytes FROM format WHERE sum=?1 AND length(bytes)<=?2",
        params![format, MAX_SQL_FIELD],
        |r| r.get(0),
    )?;
    if format_sum(&bytes) != format {
        return Err(Error::Damage);
    }
    let form = Format::parse(std::str::from_utf8(&bytes).map_err(|_| Error::Damage)?)
        .map_err(|_| Error::Damage)?;
    let mut talk = Talk::saved(id.clone(), form, rules).map_err(|_| Error::Damage)?;
    let mut previous = talk_sum(id, &format, rules, &key);
    let mut stmt = db.prepare(SELECT_ROWS)?;
    let mut rows = stmt.query(params![id.as_str(), MAX_SQL_FIELD, n + 1])?;
    let mut bodies = 0i64;
    for expected in 1..=n {
        let row = rows.next()?.ok_or(Error::Damage)?;
        let fields = Fields::read(row)?;
        if fields.n != expected {
            return Err(Error::Damage);
        }
        let body = fields.body(row)?;
        bodies += i64::from(body.is_some());
        previous = fields.sum(&previous);
        if previous != row.get::<_, [u8; 32]>(20)? {
            return Err(Error::Damage);
        }
        talk::apply(&mut talk, fields.decode(previous)?, body).map_err(|_| Error::Damage)?;
    }
    let (saved_rows, saved_bodies): (i64, i64) = db.query_row(
        "SELECT (SELECT count(*) FROM entry WHERE talk=?1), (SELECT count(*) FROM body WHERE talk=?1)",
        [id.as_str()],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if saved_rows != n
        || bodies != saved_bodies
        || previous != sum
        || talk.current(MAIN).is_none()
        || ended != talk.result(MAIN).is_some_and(|r| r.outcome.is_some())
    {
        return Err(Error::Damage);
    }
    Ok(Some(Loaded { talk, key, ended }))
}

const SELECT_ROWS: &str = "SELECT e.*, b.salt, b.text FROM entry e LEFT JOIN body b USING(talk,n)
    WHERE e.talk=?1 AND length(e.data)<=?2 AND (b.text IS NULL OR length(CAST(b.text AS BLOB))<=?2)
    AND length(e.slot)<=?2 AND length(e.rid)<=?2 AND length(e.kind)<=?2 ORDER BY e.n LIMIT ?3";

struct Fields {
    id: String,
    n: i64,
    run: i64,
    ord: i64,
    step: i64,
    lap: i64,
    panel: i64,
    grp: i64,
    seat: i64,
    slot: String,
    rev: i64,
    part: i64,
    act: String,
    kind: String,
    late: i64,
    at: i64,
    used: i64,
    door: String,
    rid: String,
    hash: Vec<u8>,
    data: Vec<u8>,
}

impl Fields {
    fn encode(planned: &Planned) -> Result<Self, Error> {
        let row = &planned.draft.row;
        let p = row.place;
        let mut f = Self {
            id: row.talk.as_str().into(),
            n: num(planned.n.get())?,
            run: p.run.into(),
            ord: row.ord.into(),
            step: p.step.into(),
            lap: p.lap.into(),
            panel: p.track.panel.into(),
            grp: p.track.grp.into(),
            seat: 0,
            slot: String::new(),
            rev: 0,
            part: 0,
            act: String::new(),
            kind: String::new(),
            late: 0,
            at: row.at,
            used: num(row.used.as_nanos())?,
            door: match row.door {
                Door::Terminal => "terminal",
                Door::Cli => "cli",
                Door::Relay => "relay",
                Door::Engine => "engine",
            }
            .into(),
            rid: row.action.request_id().map_or("", RequestId::as_str).into(),
            hash: Vec::new(),
            data: serde_json::to_vec(&row.data).map_err(|_| Error::Damage)?,
        };
        if f.n > MAX_ROWS
            || f.data.len() > MAX_FIELD
            || f.rid.len() > MAX_FIELD
            || planned
                .draft
                .body
                .as_ref()
                .is_some_and(|b| b.len() > MAX_FIELD)
        {
            return Err(Error::Damage);
        }
        f.act = match &row.action {
            Action::Open(_) => "open",
            Action::Join(s) => {
                f.seat = s.get().into();
                "join"
            }
            Action::Shown(s) => {
                f.seat = s.get().into();
                "shown"
            }
            Action::Say { key, kind, arrival } => {
                f.seat = key.seat.get().into();
                f.slot.clone_from(&key.slot);
                f.rev = key.rev.into();
                f.part = key.part.into();
                f.kind.clone_from(kind);
                f.late = i64::from(*arrival == Arrival::Late);
                "say"
            }
            Action::Close => "close",
            Action::Order(_) => "order",
            Action::Rule(_) => "rule",
            Action::Stop(_) => "stop",
            Action::Silent(s) => {
                f.seat = s.get().into();
                "silent"
            }
            Action::Record { kind } => {
                f.kind.clone_from(kind);
                "record"
            }
        }
        .into();
        Ok(f)
    }

    fn read(r: &rusqlite::Row<'_>) -> Result<Self, Error> {
        Ok(Self {
            id: r.get(0)?,
            n: r.get(1)?,
            run: r.get(2)?,
            ord: r.get(3)?,
            step: r.get(4)?,
            lap: r.get(5)?,
            panel: r.get(6)?,
            grp: r.get(7)?,
            seat: r.get(8)?,
            slot: r.get(9)?,
            rev: r.get(10)?,
            part: r.get(11)?,
            act: r.get(12)?,
            kind: r.get(13)?,
            late: r.get(14)?,
            at: r.get(15)?,
            used: r.get(16)?,
            door: r.get(17)?,
            rid: r.get(18)?,
            hash: r.get(19)?,
            data: r.get(21)?,
        })
    }

    fn sum(&self, previous: &[u8; 32]) -> [u8; 32] {
        row_sum(
            previous,
            &[
                self.n, self.run, self.ord, self.step, self.lap, self.panel, self.grp, self.seat,
                self.rev, self.part, self.late, self.at, self.used,
            ],
            &[
                self.id.as_bytes(),
                self.slot.as_bytes(),
                self.act.as_bytes(),
                self.kind.as_bytes(),
                self.door.as_bytes(),
                self.rid.as_bytes(),
                &self.hash,
                &self.data,
            ],
        )
    }

    fn insert(&self, db: &Connection, sum: &[u8; 32]) -> Result<(), Error> {
        db.execute("INSERT INTO entry VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22)",
            params![self.id,self.n,self.run,self.ord,self.step,self.lap,self.panel,self.grp,self.seat,self.slot,self.rev,self.part,
            self.act,self.kind,self.late,self.at,self.used,self.door,self.rid,self.hash,sum,self.data])?;
        Ok(())
    }

    fn body(&self, row: &rusqlite::Row<'_>) -> Result<Option<String>, Error> {
        match (
            self.hash.len(),
            row.get::<_, Option<[u8; 32]>>(22)?,
            row.get::<_, Option<String>>(23)?,
        ) {
            (0, None, None) => Ok(None),
            (32, Some(salt), Some(text)) if body_sum(&salt, &text) == self.hash.as_slice() => {
                Ok(Some(text))
            }
            _ => Err(Error::Damage),
        }
    }

    fn decode(self, sum: [u8; 32]) -> Result<Entry<Payload>, Error> {
        let head = || SeatId::new(num(self.seat)?).ok_or(Error::Damage);
        let rid = || RequestId::new(self.rid).ok_or(Error::Damage);
        let action = match self.act.as_str() {
            "open" => Action::Open(rid()?),
            "join" => Action::Join(head()?),
            "shown" => Action::Shown(head()?),
            "say" => Action::Say {
                key: PartKey {
                    seat: head()?,
                    slot: self.slot,
                    rev: num(self.rev)?,
                    part: num(self.part)?,
                },
                kind: self.kind,
                arrival: match self.late {
                    0 => Arrival::OnTime,
                    1 => Arrival::Late,
                    _ => return Err(Error::Damage),
                },
            },
            "close" => Action::Close,
            "order" => Action::Order(rid()?),
            "rule" => Action::Rule(rid()?),
            "stop" => Action::Stop(rid()?),
            "silent" => Action::Silent(head()?),
            "record" => Action::Record { kind: self.kind },
            _ => return Err(Error::Damage),
        };
        let door = match self.door.as_str() {
            "terminal" => Door::Terminal,
            "cli" => Door::Cli,
            "relay" => Door::Relay,
            "engine" => Door::Engine,
            _ => return Err(Error::Damage),
        };
        Ok(Entry {
            n: EntryNo::new(num(self.n)?).ok_or(Error::Damage)?,
            sum,
            hash: if self.hash.is_empty() {
                None
            } else {
                Some(self.hash.try_into().map_err(|_| Error::Damage)?)
            },
            row: Row {
                talk: TalkId::parse(&self.id).ok_or(Error::Damage)?,
                action,
                door,
                at: self.at,
                used: Duration::from_nanos(num(self.used)?),
                ord: num(self.ord)?,
                place: Place {
                    run: num(self.run)?,
                    step: num(self.step)?,
                    lap: num(self.lap)?,
                    track: TrackId {
                        panel: num(self.panel)?,
                        grp: num(self.grp)?,
                    },
                },
                data: serde_json::from_slice::<Data<Payload>>(&self.data)
                    .map_err(|_| Error::Damage)?,
            },
        })
    }
}

fn num<S, T: TryFrom<S>>(value: S) -> Result<T, Error> {
    T::try_from(value).map_err(|_| Error::Damage)
}

#[cfg(test)]
mod tests;
