//! The private files of a runner in the home, and the work folder of its agents.

use std::fs::{self, DirBuilder, File, TryLockError};
use std::io::{ErrorKind, Read, Seek, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use hall_core::integrity::tag;

use crate::host::{Error, Home};
use crate::store;

const WORDS_CAP: u64 = 64 * 1024;
const COUNT_CAP: u64 = 1024 * 1024;
const LOCK_TRIES: usize = 500;
const LOCK_STEP: Duration = Duration::from_millis(10);

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> Error + '_ {
    move |source| Error::Io {
        path: path.to_path_buf(),
        source,
    }
}

pub struct Words {
    pub lead: String,
    /// The words of the seats in their order.
    pub seats: Vec<String>,
}

/// The words of a talk. Nothing if the file is absent or damaged.
pub fn words(home: &Home, talk: &str, seats: usize) -> Result<Option<Words>, Error> {
    let Some(text) = home.read(&format!("{talk}.words"), WORDS_CAP)? else {
        return Ok(None);
    };
    let word = |name: &str| {
        let form = format!("{talk}-{name}-");
        text.lines()
            .find_map(|line| line.strip_prefix(&format!("{name} ")))
            .filter(|word| word.len() == form.len() + 8 && word.starts_with(&form))
            .map(str::to_owned)
    };
    let lead = word("lead");
    let seats: Option<_> = (1..=seats).map(|n| word(&format!("s{n}"))).collect();
    Ok(lead.zip(seats).map(|(lead, seats)| Words { lead, seats }))
}

/// The saved number of starts of one talk, for all its runners. Each start is one byte.
pub struct Count {
    path: PathBuf,
    file: File,
}

impl Count {
    pub fn open(home: &Home, talk: &str) -> Result<Self, Error> {
        let name = format!("{talk}.starts");
        let file = home.file(&name)?;
        home.sync()?;
        Ok(Self {
            path: home.dir().join(name),
            file,
        })
    }

    /// Save the starts of a group with one flush, but none above the cap. Return how many of them
    /// are saved, and the new number.
    pub fn add(&mut self, wanted: usize, cap: u64) -> Result<(usize, u64), Error> {
        self.hold()?;
        let result = self.read().and_then(|used| {
            let left = usize::try_from(cap.saturating_sub(used)).unwrap_or(usize::MAX);
            let saved = wanted.min(left);
            if saved > 0 {
                self.file
                    .write_all(&vec![b'.'; saved])
                    .and_then(|()| self.file.sync_all())
                    .map_err(io(&self.path))?;
            }
            Ok((saved, used + saved as u64))
        });
        self.file.unlock().map_err(io(&self.path))?;
        result
    }

    /// Take back saved starts that did not happen and can not happen any more.
    pub fn take_back(&mut self, starts: usize) -> Result<(), Error> {
        self.hold()?;
        let result = self.read().and_then(|used| {
            self.file
                .set_len(used.saturating_sub(starts as u64))
                .and_then(|()| self.file.sync_all())
                .map_err(io(&self.path))
        });
        self.file.unlock().map_err(io(&self.path))?;
        result
    }

    /// The number of saved starts.
    pub fn read(&self) -> Result<u64, Error> {
        let mut text = Vec::new();
        let mut file = &self.file;
        file.rewind()
            .and_then(|()| file.take(COUNT_CAP + 1).read_to_end(&mut text))
            .map_err(io(&self.path))?;
        let used = text.len() as u64;
        if used > COUNT_CAP || text.iter().any(|&byte| byte != b'.') {
            return Err(Error::Count(self.path.clone()));
        }
        Ok(used)
    }

    fn hold(&self) -> Result<(), Error> {
        for _ in 0..LOCK_TRIES {
            match self.file.try_lock() {
                Ok(()) => return Ok(()),
                Err(TryLockError::WouldBlock) => sleep(LOCK_STEP),
                Err(TryLockError::Error(error)) => return Err(io(&self.path)(error)),
            }
        }
        Err(Error::Count(self.path.clone()))
    }
}

/// Take the lock of a seat, or nothing if an agent still holds it. The lock goes to the
/// next agent too and ends when nobody has it open, so no call here gives it back.
pub fn seat_lock(home: &Home, talk: &str, seat: &str) -> Result<Option<File>, Error> {
    let name = format!("{talk}-{seat}.lock");
    let file = home.file(&name)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(io(&home.dir().join(name))(error)),
    }
}

/// The hall refused this seat. Another run must not pay for it again.
pub fn full_seat(home: &Home, talk: &str, seat: &str) -> Result<bool, Error> {
    Ok(home.read(&format!("{talk}-{seat}.full"), 1)?.is_some())
}

pub fn save_full_seat(home: &Home, talk: &str, seat: &str) -> Result<(), Error> {
    let name = format!("{talk}-{seat}.full");
    home.file(&name)?
        .sync_all()
        .map_err(io(&home.dir().join(name)))?;
    home.sync()
}

/// The folder in which the agents work.
pub struct Work {
    pub path: PathBuf,
    /// The hall made this folder and removes it.
    own: bool,
}

impl Work {
    pub fn given(home: &Home, dir: &str) -> Result<Self, &'static str> {
        let path = fs::canonicalize(dir)
            .ok()
            .filter(|path| path.is_dir())
            .ok_or("The value of --dir is no folder.")?;
        let hall = fs::canonicalize(home.dir())
            .map_err(|_| "The hall could not check the value of --dir.")?;
        if holds(&path, &hall) || holds(&hall, &path) {
            return Err("The folder of --dir holds the home of the hall, or lies in it.");
        }
        Ok(Self { path, own: false })
    }

    /// Make an empty private folder outside the home.
    pub fn empty(home: &Home) -> Result<Self, Error> {
        let base = std::env::temp_dir();
        let base = fs::canonicalize(&base).map_err(io(&base))?;
        let hall = fs::canonicalize(home.dir()).map_err(io(home.dir()))?;
        if holds(&hall, &base) {
            return Err(Error::Folder);
        }
        let name = tag(&store::entropy().map_err(|_| io(&base)(ErrorKind::Other.into()))?);
        let path = base.join(format!("hall-run-{name}"));
        DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(io(&path))?;
        Ok(Self { path, own: true })
    }

    pub fn is_given(&self) -> bool {
        !self.own
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        if self.own {
            drop(fs::remove_dir_all(&self.path));
        }
    }
}

/// Compare the folders themselves, because one folder can have more than one path. A folder
/// that can not be read counts as a match.
fn holds(outer: &Path, inner: &Path) -> bool {
    let id = |path: &Path| fs::metadata(path).map(|meta| (meta.dev(), meta.ino()));
    let Ok(outer) = id(outer) else {
        return true;
    };
    inner
        .ancestors()
        .any(|folder| id(folder).map_or(true, |folder| folder == outer))
}
