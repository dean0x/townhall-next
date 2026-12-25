//! The one process that serves a home.

use std::fs::File;
use std::io::{self, Write};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::path::Path;
use std::time::Duration;

use hall_core::text::escape;
use rustix::process::setsid;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::runtime::{Builder, Runtime};
use tokio::time::{sleep, timeout};

use crate::host::{self, Error, Home};

const GREETING: &str = concat!("hall ", env!("CARGO_PKG_VERSION"), "\n");
const LINE_CAP: u64 = 256;
const CALL_TIME: Duration = Duration::from_secs(3);
/// The wait after a failed accept, for example at a full file table.
const ACCEPT_PAUSE: Duration = Duration::from_millis(10);

/// Start the process if none serves the home. Return its greeting.
pub fn open(home: &Home) -> Result<String, Error> {
    let socket = match home.connect()? {
        Some(socket) => socket,
        None => home.start()?,
    };
    let runtime = runtime(home, &mut Builder::new_current_thread())?;
    runtime.block_on(read_greeting(socket, home.owner(), &home.log_path()))
}

async fn read_greeting(socket: StdUnixStream, owner: u32, log: &Path) -> Result<String, Error> {
    let greeting: io::Result<String> = async {
        socket.set_nonblocking(true)?;
        let socket = UnixStream::from_std(socket)?;
        if !is_user(&socket, owner)? {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut line = String::new();
        let mut reader = BufReader::new(socket.take(LINE_CAP));
        timeout(CALL_TIME, reader.read_line(&mut line)).await??;
        Ok(line)
    }
    .await;
    match greeting {
        Ok(line) if line.starts_with("hall ") && line.ends_with('\n') => {
            Ok(format!("The hall is open: {}", escape(line.trim_end())))
        }
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Err(Error::OtherUser),
        Ok(_) | Err(_) => Err(Error::Silent(log.to_path_buf())),
    }
}

/// Serve until the process ends. Return at once if another process serves the home.
pub fn run(home: &Home) -> Result<(), Error> {
    home.prepare()?;
    host::keep_new_files_private();
    let Some(lock) = home.lock()? else {
        return Ok(());
    };
    let mut log = home.log()?;
    // Without its own session the process dies with the session that started it.
    setsid().map_err(|error| Error::Start(error.to_string()))?;
    std::env::set_current_dir("/").map_err(|error| Error::Start(error.to_string()))?;
    let socket = home.bind(&lock)?;
    let runtime = runtime(home, &mut Builder::new_multi_thread())?;
    runtime.block_on(async {
        let listener =
            UnixListener::from_std(socket).map_err(|error| Error::Start(error.to_string()))?;
        note(&mut log, "ready");
        accept(listener, home.owner()).await
    })
}

/// Only accept here. The work of a connection never holds up the next one.
async fn accept(listener: UnixListener, owner: u32) -> Result<(), Error> {
    loop {
        match listener.accept().await {
            Ok((socket, _)) => {
                if is_user(&socket, owner).is_ok_and(|own| own) {
                    tokio::spawn(greet(socket));
                }
            }
            Err(_) => sleep(ACCEPT_PAUSE).await,
        }
    }
}

async fn greet(mut socket: UnixStream) {
    // The other side may already be gone. Nothing was promised to it.
    drop(
        timeout(CALL_TIME, async {
            socket.write_all(GREETING.as_bytes()).await?;
            // Stay open until the client has checked the user and gone.
            socket.read(&mut [0; 1]).await
        })
        .await,
    );
}

/// The Mac knows the user only while the other side is open.
fn is_user(socket: &UnixStream, owner: u32) -> io::Result<bool> {
    Ok(socket.peer_cred()?.uid() == owner)
}

fn runtime(home: &Home, builder: &mut Builder) -> Result<Runtime, Error> {
    builder.enable_all().build().map_err(|source| Error::Io {
        path: home.log_path(),
        source,
    })
}

/// A full disk must not end the process, so a lost line of the log is accepted.
fn note(log: &mut File, text: &str) {
    drop(writeln!(log, "{text}"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::process::geteuid;

    fn runtime() -> Runtime {
        Builder::new_current_thread().enable_all().build().unwrap()
    }

    #[test]
    fn a_connected_peer_matches_only_its_user() {
        runtime().block_on(async {
            let (_peer, socket) = UnixStream::pair().unwrap();
            let owner = geteuid().as_raw();
            assert!(is_user(&socket, owner).unwrap());
            assert!(!is_user(&socket, owner + 1).unwrap());
        });
    }

    #[test]
    fn the_client_refuses_a_greeting_from_a_different_user() {
        let (mut peer, socket) = StdUnixStream::pair().unwrap();
        peer.write_all(b"hall 0.1.0\n").unwrap();
        let result = runtime().block_on(read_greeting(
            socket,
            geteuid().as_raw() + 1,
            Path::new("serve.log"),
        ));
        assert!(matches!(result, Err(Error::OtherUser)));
    }

    #[test]
    fn a_peer_of_a_different_user_gets_no_greeting() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("hall.sock");
        runtime().block_on(async {
            let listener = UnixListener::bind(&path).unwrap();
            let server = tokio::spawn(accept(listener, geteuid().as_raw() + 1));
            let mut peer = timeout(CALL_TIME, UnixStream::connect(&path))
                .await
                .unwrap()
                .unwrap();
            let count = timeout(CALL_TIME, peer.read(&mut [0; 1]))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(count, 0);
            server.abort();
        });
    }
}
