//! A private home for one test, and children that never outlive it.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::io::{self, BufRead, BufReader, Read, Seek};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, getsid, kill_process};

/// The number that the program and its clients must have in common.
pub const PROTOCOL: u32 = 3;
pub const WAIT: Duration = Duration::from_secs(15);
const STEP: Duration = Duration::from_millis(10);
const OUTPUT_CAP: u64 = 32 * 1024 * 1024;

pub struct Home {
    temp: tempfile::TempDir,
    pub path: PathBuf,
}

impl Home {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("state");
        Self { temp, path }
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_hall"));
        command
            .env_clear()
            .env("HALL_HOME", &self.path)
            .env("HOME", self.temp.path())
            .env("PATH", "/usr/bin:/bin")
            .args(args);
        command
    }

    pub fn run(&self, args: &[&str]) -> Output {
        output(&mut self.command(args))
    }

    /// The real path of the folder that has this home and nothing of another test.
    pub fn dir(&self) -> PathBuf {
        std::fs::canonicalize(self.temp.path()).unwrap()
    }

    /// Put a program in the place of both agent programs.
    pub fn stand_in(&self, program: &str) {
        let dir = self.dir();
        for folder in ["bin", "stub", "tmp"] {
            make_dir(&dir.join(folder), 0o700);
        }
        for name in ["claude", "codex"] {
            std::os::unix::fs::symlink(program, dir.join("bin").join(name)).unwrap();
        }
    }

    /// `hall run` for this talk, with the stand-ins first in its path.
    pub fn runner(&self, talk: &str, lead: &str) -> Command {
        let dir = self.dir();
        let mut command = self.command(&["run", talk, "--lead", lead]);
        command
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", dir.join("bin").display()),
            )
            .env("TMPDIR", dir.join("tmp"));
        command
    }

    /// Start the process as a child of the test, and wait until it answers.
    pub fn serve(&self) -> Process {
        let process = Process(
            self.command(&["serve", "--detached"])
                .stdin(Stdio::null())
                .spawn()
                .unwrap(),
        );
        assert!(
            self.wait_for_answer(),
            "the process did not open its socket"
        );
        process
    }

    pub fn wait_for_answer(&self) -> bool {
        wait_until(|| self.greeting().is_some())
    }

    pub fn greeting(&self) -> Option<String> {
        let socket = UnixStream::connect(self.path.join("hall.sock")).ok()?;
        socket.set_read_timeout(Some(WAIT)).unwrap();
        let mut line = String::new();
        BufReader::new(socket.take(256)).read_line(&mut line).ok()?;
        (!line.is_empty()).then_some(line)
    }

    /// The process that holds the socket now, as the kernel names it.
    pub fn server_pid(&self) -> Option<Pid> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let socket = tokio::net::UnixStream::connect(self.path.join("hall.sock"))
                .await
                .ok()?;
            Pid::from_raw(socket.peer_cred().ok()?.pid()?)
        })
    }

    /// Wait until the process has lost the program that started it.
    pub fn is_orphan(&self, starter: Pid) -> bool {
        let Some(pid) = self.server_pid() else {
            return false;
        };
        let mut ps = Command::new("/bin/ps");
        ps.args(["-o", "ppid=", "-p", &pid.as_raw_nonzero().to_string()]);
        wait_until(|| {
            let parent = output(&mut ps);
            let parent = text(&parent.stdout).trim();
            // A Linux session can have its own collector of orphans, so only the Mac must show 1.
            if cfg!(target_os = "macos") {
                parent == "1"
            } else {
                !parent.is_empty() && parent != starter.as_raw_nonzero().to_string()
            }
        })
    }

    pub fn stop_on_drop(&self) -> Detached<'_> {
        Detached(self)
    }
}

/// Ends the process that left the test, because it is no child of the test.
pub struct Detached<'a>(&'a Home);

impl Drop for Detached<'_> {
    fn drop(&mut self) {
        // The process leads its own session, so this can never name a program of someone else.
        if let Some(pid) = self.0.server_pid()
            && getsid(Some(pid)).ok() == Some(pid)
        {
            kill_process(pid, Signal::KILL).unwrap();
        }
    }
}

pub struct Process(pub Child);

impl Process {
    pub fn wait(&mut self) -> ExitStatus {
        self.wait_within(WAIT)
    }

    fn wait_within(&mut self, limit: Duration) -> ExitStatus {
        let mut status = None;
        wait_within(limit, || {
            status = self.0.try_wait().unwrap();
            status.is_some()
        });
        status.expect("the child did not end in time")
    }

    pub fn kill(&mut self) {
        self.0.kill().unwrap();
        self.wait();
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Ok(None) = self.0.try_wait() {
            drop(self.0.kill());
            drop(self.0.wait());
        }
    }
}

/// A runner in the background. Its output goes to files that the test can read at each time.
pub struct Runner {
    pub process: Process,
    out: PathBuf,
}

impl Runner {
    pub fn new(command: &mut Command, dir: &Path) -> Self {
        let out = (1..)
            .map(|n| dir.join(format!("out-{n}")))
            .find(|path| !path.exists())
            .unwrap();
        let file = std::fs::File::create(&out).unwrap();
        let child = command
            .stdin(Stdio::null())
            .stdout(file.try_clone().unwrap())
            .stderr(file)
            .spawn()
            .unwrap();
        Self {
            process: Process(child),
            out,
        }
    }

    pub fn text(&self) -> String {
        std::fs::read_to_string(&self.out).unwrap()
    }

    pub fn says(&self, line: &str) {
        let said = wait_until(|| self.text().contains(line));
        assert!(said, "No line: {line}\n{}", self.text());
    }

    pub fn signal(&self, signal: Signal) {
        kill_process(Pid::from_child(&self.process.0), signal).unwrap();
    }

    pub fn end(self) -> (Option<i32>, String) {
        self.end_within(WAIT)
    }

    pub fn end_within(mut self, limit: Duration) -> (Option<i32>, String) {
        let status = self.process.wait_within(limit);
        (status.code(), self.text())
    }

    pub fn stop(self) -> String {
        self.signal(Signal::TERM);
        let (exit, text) = self.end();
        assert_eq!(exit, Some(1), "{text}");
        text
    }
}

pub fn wait_until(done: impl FnMut() -> bool) -> bool {
    wait_within(WAIT, done)
}

pub fn wait_within(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if done() {
            return true;
        }
        thread::sleep(STEP);
    }
    false
}

/// Files keep the wait independent of a grandchild that inherits an output.
pub fn output(command: &mut Command) -> Output {
    output_with_input(command, Stdio::null())
}

pub fn output_with_input(command: &mut Command, input: Stdio) -> Output {
    Capture::start(command, input).wait()
}

pub struct Capture {
    process: Process,
    stdout: std::fs::File,
    stderr: std::fs::File,
}

impl Capture {
    pub fn start(command: &mut Command, input: Stdio) -> Self {
        let (stdout, stderr) = (tempfile::tempfile().unwrap(), tempfile::tempfile().unwrap());
        let process = Process(
            command
                .stdin(input)
                .stdout(stdout.try_clone().unwrap())
                .stderr(stderr.try_clone().unwrap())
                .spawn()
                .unwrap(),
        );
        Self {
            process,
            stdout,
            stderr,
        }
    }

    pub fn peek_stdout(&self, access: impl FnOnce(&[u8]) -> bool) -> bool {
        use std::os::unix::fs::FileExt;
        let mut bytes = [0; 8192];
        let n = self.stdout.read_at(&mut bytes, 0).unwrap();
        access(&bytes[..n])
    }

    pub fn wait(mut self) -> Output {
        Output {
            status: self.process.wait(),
            stdout: read(self.stdout).unwrap(),
            stderr: read(self.stderr).unwrap(),
        }
    }
}

fn read(mut file: std::fs::File) -> io::Result<Vec<u8>> {
    file.rewind()?;
    let mut bytes = Vec::new();
    file.take(OUTPUT_CAP).read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}

pub fn make_dir(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir(path).unwrap();
    std::fs::set_permissions(path, PermissionsExt::from_mode(mode)).unwrap();
}
