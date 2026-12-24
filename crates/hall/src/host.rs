//! The private home of the hall on this computer, the lock, the socket and the start of the process.

use std::env;
use std::fs::{self, DirBuilder, File, Metadata, OpenOptions, TryLockError};
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use hall_core::text::escape;
use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use rustix::process::{geteuid, umask};
use thiserror::Error;

const DIR_MODE: u32 = 0o700;
const FILE_MODE: u32 = 0o600;
const SOCKET: &str = "hall.sock";
const LOCK: &str = "serve.lock";
const LOG: &str = "serve.log";

const START_TIME: Duration = Duration::from_secs(10);
const START_STEP: Duration = Duration::from_millis(25);
const START_TEXT: u64 = 4096;

#[derive(Debug, Error)]
pub enum Error {
    #[error("Set HOME or HALL_HOME first.")]
    NoHome,
    #[error("The path of the hall folder is too long. Set HALL_HOME to a shorter one: {}", shown(.0))]
    LongPath(PathBuf),
    #[error("Not safe: {} must be {what} of your own user with mode {mode:04o}, and not a link.", shown(.path))]
    NotPrivate {
        path: PathBuf,
        what: &'static str,
        mode: u32,
    },
    #[cfg(target_os = "macos")]
    #[error("Not safe: an access list lets others use {}", shown(.0))]
    AccessList(PathBuf),
    #[error("The sandbox of this session blocks the hall. Nothing was saved.")]
    Sandbox,
    #[error("Another user has the socket of the hall.")]
    OtherUser,
    #[error("The hall did not start: {0}")]
    Start(String),
    #[error("The hall did not answer. Read {}", shown(.0))]
    Silent(PathBuf),
    #[error("The hall could not use {}: {source}", shown(.path))]
    Io { path: PathBuf, source: io::Error },
}

fn shown(path: &Path) -> String {
    escape(&path.to_string_lossy())
}

fn at(path: &Path) -> impl FnOnce(io::Error) -> Error + '_ {
    move |source| Error::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// The folder that holds all state, and the user that must own it.
pub struct Home {
    dir: PathBuf,
    owner: u32,
}

/// The proof that this process is the only one that serves the home.
pub struct Lock {
    _file: File,
}

impl Home {
    pub fn discover() -> Result<Self, Error> {
        let dir = match env::var_os("HALL_HOME") {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            Some(_) => return Err(Error::NoHome),
            None => env::home_dir()
                .filter(|home| !home.as_os_str().is_empty())
                .ok_or(Error::NoHome)?
                .join(".hall"),
        };
        Self::new(&dir, geteuid().as_raw())
    }

    fn new(dir: &Path, owner: u32) -> Result<Self, Error> {
        let dir = std::path::absolute(dir).map_err(at(dir))?;
        if SocketAddr::from_pathname(dir.join(SOCKET)).is_err() {
            return Err(Error::LongPath(dir));
        }
        Ok(Self { dir, owner })
    }

    pub fn log_path(&self) -> PathBuf {
        self.dir.join(LOG)
    }

    /// Make the folder, or check it with all that it holds. Only the process calls this.
    pub fn prepare(&self) -> Result<(), Error> {
        match DirBuilder::new().mode(DIR_MODE).create(&self.dir) {
            Ok(()) => clear_access_list(&self.dir)?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(at(&self.dir)(error)),
        }
        self.check_dir()?;
        check_access_list(&self.dir)?;
        for name in [LOCK, LOG] {
            let path = self.dir.join(name);
            if let Some(metadata) = metadata(&path)? {
                self.check_file(&path, &metadata)?;
                check_access_list(&path)?;
            }
        }
        Ok(())
    }

    /// Return nothing if another process serves this home.
    pub fn lock(&self) -> Result<Option<Lock>, Error> {
        let path = self.dir.join(LOCK);
        let file = self.open(&path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Lock { _file: file })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(at(&path)(error)),
        }
    }

    pub fn log(&self) -> Result<File, Error> {
        self.open(&self.log_path())
    }

    /// Remove the socket of a dead process and make a new one. Only the holder of the lock can.
    pub fn bind(&self, _lock: &Lock) -> Result<UnixListener, Error> {
        let path = self.dir.join(SOCKET);
        if let Some(metadata) = metadata(&path)? {
            if !metadata.file_type().is_socket() || metadata.uid() != self.owner {
                return Err(not_private(&path, "a socket", FILE_MODE));
            }
            fs::remove_file(&path).map_err(at(&path))?;
        }
        let socket = UnixListener::bind(&path).map_err(at(&path))?;
        socket.set_nonblocking(true).map_err(at(&path))?;
        Ok(socket)
    }

    /// Return nothing if no process serves this home. The caller must check the peer user.
    pub fn connect(&self) -> Result<Option<UnixStream>, Error> {
        if metadata(&self.dir)?.is_none() {
            return Ok(None);
        }
        self.check_dir()?;
        let path = self.dir.join(SOCKET);
        match UnixStream::connect(&path) {
            Ok(socket) => Ok(Some(socket)),
            Err(error) if error.raw_os_error() == Some(Errno::NOTSOCK.raw_os_error()) => {
                Err(not_private(&path, "a socket", FILE_MODE))
            }
            Err(error) => match error.kind() {
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => Ok(None),
                io::ErrorKind::PermissionDenied => Err(Error::Sandbox),
                _ => Err(at(&path)(error)),
            },
        }
    }

    /// Start the process and wait until it answers. The caller must end soon after this,
    /// because the process then gets parent process 1 and outlives the session.
    pub fn start(&self) -> Result<UnixStream, Error> {
        let program = env::current_exe().map_err(at(Path::new("hall")))?;
        let mut child = Command::new(&program)
            .args(["serve", "--detached"])
            .env("HALL_HOME", &self.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(at(&program))?;
        let end = Instant::now() + START_TIME;
        while Instant::now() < end {
            if let Some(socket) = self.connect()? {
                return Ok(socket);
            }
            // A process that ends well found another one that holds the lock.
            if let Some(status) = child.try_wait().map_err(at(&program))?
                && !status.success()
            {
                return Err(Error::Start(last_words(&mut child)));
            }
            std::thread::sleep(START_STEP);
        }
        Err(Error::Silent(self.log_path()))
    }

    fn check_dir(&self) -> Result<(), Error> {
        let metadata = fs::symlink_metadata(&self.dir).map_err(at(&self.dir))?;
        if !metadata.is_dir() || !self.is_private(&metadata, DIR_MODE) {
            return Err(not_private(&self.dir, "a folder", DIR_MODE));
        }
        Ok(())
    }

    fn check_file(&self, path: &Path, metadata: &Metadata) -> Result<(), Error> {
        if !metadata.is_file() || !self.is_private(metadata, FILE_MODE) {
            return Err(not_private(path, "a file", FILE_MODE));
        }
        Ok(())
    }

    fn is_private(&self, metadata: &Metadata, mode: u32) -> bool {
        metadata.uid() == self.owner && metadata.permissions().mode() & 0o7777 == mode
    }

    /// Open or make a private file. The check reads the open file, so nobody can swap it.
    fn open(&self, path: &Path) -> Result<File, Error> {
        let file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .mode(FILE_MODE)
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
            .open(path)
            .map_err(|error| match error.raw_os_error() {
                Some(code) if code == Errno::LOOP.raw_os_error() => {
                    not_private(path, "a file", FILE_MODE)
                }
                _ => at(path)(error),
            })?;
        self.check_file(path, &file.metadata().map_err(at(path))?)?;
        Ok(file)
    }
}

/// Make each new file and socket of this process private. Call it before the first thread,
/// because the whole process shares this value.
pub fn keep_new_files_private() {
    umask(Mode::from_bits_truncate(0o177));
}

fn not_private(path: &Path, what: &'static str, mode: u32) -> Error {
    Error::NotPrivate {
        path: path.to_path_buf(),
        what,
        mode,
    }
}

/// Read the path itself, not the target of a link.
fn metadata(path: &Path) -> Result<Option<Metadata>, Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) => match error.kind() {
            io::ErrorKind::NotFound => Ok(None),
            io::ErrorKind::PermissionDenied => Err(Error::Sandbox),
            _ => Err(at(path)(error)),
        },
    }
}

fn last_words(child: &mut Child) -> String {
    let mut bytes = Vec::new();
    if let Some(stderr) = child.stderr.take() {
        // The text is only for the person. Without it the status still says that the start failed.
        drop(stderr.take(START_TEXT).read_to_end(&mut bytes));
    }
    let text = String::from_utf8_lossy(&bytes);
    match text.trim() {
        "" => "it gave no reason".into(),
        text => escape(text),
    }
}

#[cfg(not(target_os = "macos"))]
fn clear_access_list(_path: &Path) -> Result<(), Error> {
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn check_access_list(_path: &Path) -> Result<(), Error> {
    Ok(())
}

#[cfg(target_os = "macos")]
use access_list::{check as check_access_list, clear as clear_access_list};

/// The Mac can give other users rights that the mode does not show.
#[cfg(target_os = "macos")]
mod access_list {
    use std::path::Path;
    use std::process::{Command, Stdio};

    use super::Error;

    // macOS allows at most 128 entries.
    const ENTRIES: usize = 128;

    fn run(tool: &str, args: &[&str], path: Option<&Path>) -> Option<String> {
        let result = Command::new(tool)
            .env_clear()
            .env("LC_ALL", "C")
            .args(args)
            .args(path)
            .stdin(Stdio::null())
            .output()
            .ok()?;
        if !result.status.success() || !result.stderr.is_empty() {
            return None;
        }
        String::from_utf8(result.stdout).ok()
    }

    pub fn clear(path: &Path) -> Result<(), Error> {
        run("/bin/chmod", &["-N"], Some(path))
            .map(drop)
            .ok_or_else(|| Error::AccessList(path.to_path_buf()))
    }

    pub fn check(path: &Path) -> Result<(), Error> {
        // `-b` escapes the name, so the first line is always the full header.
        run("/bin/ls", &["-lde", "-b"], Some(path))
            .filter(|lines| only_owner(lines))
            .map(drop)
            .ok_or_else(|| Error::AccessList(path.to_path_buf()))
    }

    /// Read the entry lines. The sign after the mode is not enough, because a file attribute
    /// can hide it.
    fn only_owner(lines: &str) -> bool {
        let Some((header, entries)) = lines.split_once('\n') else {
            return false;
        };
        if header.len() < 11 || !header.starts_with(['-', 'd']) {
            return false;
        }
        let mut owner = None;
        entries.lines().enumerate().all(|(n, line)| {
            let Some((principal, effect)) = entry(n, line) else {
                return false;
            };
            match effect {
                "deny" => true,
                "allow" => {
                    let user = owner.get_or_insert_with(|| run("/usr/bin/id", &["-un"], None));
                    user.as_deref().and_then(|user| user.strip_suffix('\n'))
                        == principal.strip_prefix("user:")
                        && principal.starts_with("user:")
                }
                _ => false,
            }
        })
    }

    fn entry(n: usize, line: &str) -> Option<(&str, &str)> {
        let (index, entry) = line.trim_start().split_once(": ")?;
        if n >= ENTRIES || index.parse::<usize>().ok()? != n {
            return None;
        }
        let (entry, rights) = entry.rsplit_once(' ')?;
        let (principal, effect) = entry.rsplit_once(' ')?;
        if rights.is_empty() || principal.is_empty() {
            return None;
        }
        Some((
            principal.strip_suffix(" inherited").unwrap_or(principal),
            effect,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> (tempfile::TempDir, Home) {
        let temp = tempfile::tempdir().unwrap();
        let home = Home::new(&temp.path().join("state"), geteuid().as_raw()).unwrap();
        (temp, home)
    }

    #[test]
    fn a_folder_of_another_user_is_refused() {
        let (_temp, mut home) = home();
        home.prepare().unwrap();
        home.owner += 1;
        assert!(matches!(home.prepare(), Err(Error::NotPrivate { .. })));
        assert!(matches!(home.connect(), Err(Error::NotPrivate { .. })));
    }

    #[test]
    fn a_file_of_another_user_with_the_right_mode_is_refused() {
        let (_temp, mut home) = home();
        home.prepare().unwrap();
        drop(home.log().unwrap());
        drop(home.lock().unwrap());
        home.owner += 1;
        assert!(matches!(home.log(), Err(Error::NotPrivate { .. })));
        assert!(matches!(home.lock(), Err(Error::NotPrivate { .. })));
    }

    #[test]
    fn a_socket_of_another_user_stays_in_its_place() {
        let (_temp, mut home) = home();
        home.prepare().unwrap();
        let lock = home.lock().unwrap().unwrap();
        drop(home.bind(&lock).unwrap());
        home.owner += 1;
        assert!(matches!(home.bind(&lock), Err(Error::NotPrivate { .. })));
        assert!(home.dir.join(SOCKET).exists());
    }

    #[test]
    fn a_long_path_is_refused_with_its_name() {
        let error = Home::new(&Path::new("/tmp").join("x\n".repeat(80)), 0)
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("HALL_HOME"), "{error}");
        assert!(
            error.contains("x\\u{a}x") && !error.contains('\n'),
            "{error}"
        );
    }
}
