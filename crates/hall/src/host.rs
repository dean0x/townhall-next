//! The private home of the hall on this computer, the lock, the socket and the start of the process.

use std::env;
#[cfg(not(target_os = "macos"))]
use std::fs::DirBuilder;
use std::fs::{self, File, Metadata, OpenOptions, TryLockError};
use std::io::{self, Read};
#[cfg(not(target_os = "macos"))]
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use hall_core::text::escape;
use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use rustix::process::{Resource, geteuid, getrlimit, setrlimit, umask};
use thiserror::Error;

const DIR_MODE: u32 = 0o700;
const FILE_MODE: u32 = 0o600;
const SOCKET: &str = "hall.sock";
const LOG: &str = "serve.log";

const FILES: u64 = 8192;

const START_TIME: Duration = Duration::from_secs(10);
const START_STEP: Duration = Duration::from_millis(25);
const START_RETRY: Duration = Duration::from_millis(250);
const START_POLLS: u128 = 1 + START_TIME.as_millis() / START_STEP.as_millis();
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
    /// The full text of a `hall serve` that failed.
    #[error("{0}")]
    Serve(String),
    #[error("The hall did not answer. Read {}", shown(.0))]
    Silent(PathBuf),
    #[error("{}", crate::wire::INCOMPATIBLE)]
    Protocol,
    #[error(
        "The open request file is not available. Keep the file and check hall watch. Use --again to open a new talk."
    )]
    RequestFile,
    #[error("The hall can not read the number of starts in {}. No agent starts. Check this file.", shown(.0))]
    Count(PathBuf),
    #[error("The temporary folder lies in the home of the hall. Set TMPDIR to another folder.")]
    Folder,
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

    pub(crate) fn new(dir: &Path, owner: u32) -> Result<Self, Error> {
        let dir = std::path::absolute(dir).map_err(at(dir))?;
        if SocketAddr::from_pathname(dir.join(SOCKET)).is_err() {
            return Err(Error::LongPath(dir));
        }
        Ok(Self { dir, owner })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn owner(&self) -> u32 {
        self.owner
    }

    pub fn log_path(&self) -> PathBuf {
        self.dir.join(LOG)
    }

    #[cfg(not(target_os = "macos"))]
    fn create_dir(&self) -> Result<(), Error> {
        match DirBuilder::new().mode(DIR_MODE).create(&self.dir) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(at(&self.dir)(error)),
        }
    }

    #[cfg(target_os = "macos")]
    fn create_dir(&self, clear: impl FnOnce(&Path) -> Result<(), Error>) -> Result<(), Error> {
        use rustix::fs::{CWD, RenameFlags, renameat_with};

        if metadata(&self.dir)?.is_some() {
            return Ok(());
        }
        let parent = self.dir.parent().ok_or(Error::NoHome)?;
        let stage = tempfile::Builder::new()
            .prefix(".hall-")
            .permissions(fs::Permissions::from_mode(DIR_MODE))
            .tempdir_in(parent)
            .map_err(at(&self.dir))?;
        // The final name must not inherit the access list of its parent.
        clear(stage.path())?;
        self.check_dir(
            stage.path(),
            &fs::symlink_metadata(stage.path()).map_err(at(stage.path()))?,
        )?;
        match renameat_with(CWD, stage.path(), CWD, &self.dir, RenameFlags::NOREPLACE) {
            Ok(()) => {
                drop(stage.keep());
                Ok(())
            }
            Err(Errno::EXIST) => Ok(()),
            Err(error) => Err(at(&self.dir)(error.into())),
        }
    }

    /// Make the folder, or check it with all that it holds. Only the process calls this.
    pub fn prepare(&self) -> Result<(), Error> {
        #[cfg(target_os = "macos")]
        self.create_dir(access_list::clear)?;
        #[cfg(not(target_os = "macos"))]
        self.create_dir()?;
        self.check_dir(
            &self.dir,
            &fs::symlink_metadata(&self.dir).map_err(at(&self.dir))?,
        )?;
        check_access_list(&self.dir)?;
        let path = self.log_path();
        if let Some(metadata) = metadata(&path)? {
            self.check_file(&path, &metadata)?;
            check_access_list(&path)?;
        }
        Ok(())
    }

    /// Return nothing if another process serves this home.
    pub fn lock(&self) -> Result<Option<Lock>, Error> {
        let folder = OpenOptions::new()
            .read(true)
            .custom_flags((OFlags::DIRECTORY | OFlags::NOFOLLOW).bits() as i32)
            .open(&self.dir)
            .map_err(at(&self.dir))?;
        self.check_dir(&self.dir, &folder.metadata().map_err(at(&self.dir))?)?;
        match folder.try_lock() {
            Ok(()) => Ok(Some(Lock { _file: folder })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(at(&self.dir)(error)),
        }
    }

    pub fn log(&self) -> Result<File, Error> {
        self.open(&self.log_path())
    }

    /// Open or make a private file of this folder. A write goes to its end.
    pub fn file(&self, name: &str) -> Result<File, Error> {
        self.open(&self.dir.join(name))
    }

    /// Read a private file. Nothing if it is absent, too long or no UTF-8.
    pub fn read(&self, name: &str, cap: u64) -> Result<Option<String>, Error> {
        let path = self.dir.join(name);
        if !check_store_path(&path, false, self.owner)? {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        self.open(&path)?
            .take(cap + 1)
            .read_to_end(&mut bytes)
            .map_err(at(&path))?;
        Ok(String::from_utf8(bytes)
            .ok()
            .filter(|text| text.len() as u64 <= cap))
    }

    /// Keep the names of new files after a loss of power.
    pub fn sync(&self) -> Result<(), Error> {
        File::open(&self.dir)
            .and_then(|dir| dir.sync_all())
            .map_err(at(&self.dir))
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
        let Some(metadata) = metadata(&self.dir)? else {
            return Ok(None);
        };
        self.check_dir(&self.dir, &metadata)?;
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
        self.start_until(Instant::now() + START_TIME)
    }

    pub fn start_until(&self, end: Instant) -> Result<UnixStream, Error> {
        let program = env::current_exe().map_err(at(Path::new("hall")))?;
        let mut command = Command::new(&program);
        command
            .args(["serve", "--detached"])
            .env_clear()
            .env("HALL_HOME", &self.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child: Option<Child> = None;
        let mut next_start = Instant::now();
        for _ in 0..START_POLLS {
            if Instant::now() >= end {
                break;
            }
            if let Some(running) = &mut child
                && let Some(status) = running.try_wait().map_err(at(&program))?
            {
                if !status.success() {
                    return Err(Error::Start(last_words(running)));
                }
                // The lock holder can be in its drain, with no listener.
                child = None;
                next_start = Instant::now() + START_RETRY;
                #[cfg(debug_assertions)]
                start_deferred();
            }
            if let Some(socket) = self.connect()? {
                return Ok(socket);
            }
            let now = Instant::now();
            if child.is_none() && now >= next_start && now < end {
                child = Some(command.spawn().map_err(at(&program))?);
            }
            std::thread::sleep(
                end.saturating_duration_since(Instant::now())
                    .min(START_STEP),
            );
        }
        Err(Error::Silent(self.log_path()))
    }

    /// Start the process for a caller that goes on after this. A short `hall serve` starts it and
    /// ends, so the process does not become a child of the caller and can outlive it.
    pub fn start_apart(&self, end: Instant) -> Result<UnixStream, Error> {
        let program = env::current_exe().map_err(at(Path::new("hall")))?;
        let mut child = Command::new(&program)
            .arg("serve")
            .env_clear()
            .env("HALL_HOME", &self.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(at(&program))?;
        while Instant::now() < end {
            if let Some(status) = child.try_wait().map_err(at(&program))? {
                // The process can be open, but too slow for the short command.
                return match self.connect()? {
                    Some(socket) => Ok(socket),
                    None if status.success() => Err(Error::Silent(self.log_path())),
                    None => Err(Error::Serve(last_words(&mut child))),
                };
            }
            std::thread::sleep(START_STEP);
        }
        drop(child.kill());
        drop(child.wait());
        Err(Error::Silent(self.log_path()))
    }

    fn check_dir(&self, path: &Path, metadata: &Metadata) -> Result<(), Error> {
        if !metadata.is_dir() || !self.is_private(metadata, DIR_MODE) {
            return Err(not_private(path, "a folder", DIR_MODE));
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
        owner_mode(metadata, self.owner, mode)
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

/// A plain terminal on a Mac permits only 256 open files. That is too few for many clients, and
/// for a runner with many agents. A program that starts after this gets the same limit.
pub fn raise_file_limit() -> io::Result<()> {
    let mut files = getrlimit(Resource::Nofile);
    let target = file_target(files.maximum);
    if files.current.is_some_and(|now| now < target) {
        files.current = Some(target);
        setrlimit(Resource::Nofile, files)?;
    }
    Ok(())
}

fn file_target(hard: Option<u64>) -> u64 {
    hard.map_or(FILES, |maximum| maximum.min(FILES))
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

pub fn check_store_path(path: &Path, directory: bool, owner: u32) -> Result<bool, Error> {
    let Some(meta) = metadata(path)? else {
        return Ok(false);
    };
    let (valid, what, mode) = if directory {
        (meta.is_dir(), "a folder", DIR_MODE)
    } else {
        (meta.is_file() && meta.nlink() == 1, "a file", FILE_MODE)
    };
    if !valid || !owner_mode(&meta, owner, mode) {
        return Err(not_private(path, what, mode));
    }
    check_access_list(path)?;
    Ok(true)
}

fn owner_mode(meta: &Metadata, owner: u32, mode: u32) -> bool {
    meta.uid() == owner && meta.permissions().mode() & 0o7777 == mode
}

#[cfg(debug_assertions)]
fn start_deferred() {
    use std::os::unix::net::UnixDatagram;

    if let Some(sink) = env::var_os("HALL_TEST_START_EVENTS")
        && let Ok(socket) = UnixDatagram::unbound()
        && socket.set_nonblocking(true).is_ok()
    {
        drop(socket.send_to(b"start deferred", sink));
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
fn check_access_list(_path: &Path) -> Result<(), Error> {
    Ok(())
}

#[cfg(target_os = "macos")]
use access_list::check as check_access_list;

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
        run("/bin/chmod", &["-h", "-N"], Some(path))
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
    fn the_file_limit_respects_the_hard_limit() {
        for (hard, wanted) in [(Some(8191), 8191), (Some(8193), 8192), (None, 8192)] {
            assert_eq!(file_target(hard), wanted);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_failed_prepare_leaves_the_home_available_for_a_later_start() {
        let (_temp, home) = home();
        let error = home
            .create_dir(|path| {
                assert!(!home.dir.exists());
                Err(Error::AccessList(path.to_path_buf()))
            })
            .unwrap_err();
        assert!(matches!(error, Error::AccessList(_)));
        assert!(!home.dir.exists());
        home.prepare().unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_home_that_appears_during_prepare_stays_in_place() {
        use std::os::unix::fs::DirBuilderExt;

        let (_temp, home) = home();
        let mut inode = 0;
        home.create_dir(|_| {
            fs::DirBuilder::new()
                .mode(DIR_MODE)
                .create(&home.dir)
                .unwrap();
            inode = fs::metadata(&home.dir).unwrap().ino();
            Ok(())
        })
        .unwrap();
        assert_eq!(fs::metadata(&home.dir).unwrap().ino(), inode);
    }

    #[test]
    fn a_second_lock_cannot_take_a_held_home() {
        let (_temp, home) = home();
        home.prepare().unwrap();
        let folder = File::open(&home.dir).unwrap();
        folder.try_lock().unwrap();
        assert!(home.lock().unwrap().is_none());
        drop(folder);
        assert!(home.lock().unwrap().is_some());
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
