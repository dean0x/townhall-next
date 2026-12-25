use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};

use rustix::process::geteuid;
use tokio::io::AsyncBufReadExt;
use tokio::net::UnixListener;

use super::*;
use crate::wire::Source;

fn checked<T, E: std::fmt::Debug>(result: Result<T, E>) -> T {
    result.unwrap_or_else(|error| panic!("{error:?}"))
}

fn home() -> (tempfile::TempDir, Home) {
    let dir = checked(tempfile::tempdir());
    checked(fs::set_permissions(
        dir.path(),
        fs::Permissions::from_mode(0o700),
    ));
    let home = checked(Home::new(dir.path(), geteuid().as_raw()));
    (dir, home)
}

#[test]
fn a_repeat_open_keeps_a_private_id_and_refuses_a_partial_file() {
    let (dir, home) = home();
    let args = b"open one question";
    let first = checked(pending::Open::hold(&home, args));
    let id = first.id.clone();
    let mut paths = checked(fs::read_dir(dir.path()));
    let path = checked(paths.next().unwrap_or_else(|| panic!("No request file"))).path();
    assert!(paths.next().is_none());
    assert_eq!(checked(fs::metadata(&path)).mode() & 0o777, 0o600);
    assert_eq!(checked(fs::read_to_string(&path)), id);
    assert!(pending::Open::hold(&home, args).is_err());
    drop(first);
    let repeat = checked(pending::Open::hold(&home, args));
    assert_eq!(repeat.id, id);
    let other = checked(pending::Open::hold(&home, b"open another question"));
    assert_ne!(other.id, id);
    checked(other.remove());
    drop(repeat);
    checked(fs::write(&path, "abcd"));
    assert!(matches!(
        pending::Open::hold(&home, args),
        Err(Error::RequestFile)
    ));
    assert_eq!(checked(fs::read_to_string(&path)), "abcd");
    checked(fs::write(&path, id));
    checked(checked(pending::Open::hold(&home, args)).remove());
    assert!(!path.exists());
}

#[test]
fn repeats_the_exact_bytes_after_a_receipt_is_lost() {
    let (_dir, home) = home();
    checked(runtime()).block_on(async {
        let listener = checked(UnixListener::bind(home.dir().join("hall.sock")));
        let client = tokio::task::spawn_blocking(move || {
            call(
                &home,
                Request {
                    door: Source::Terminal,
                    call: Command::Stop {
                        talk: "tabcd".into(),
                        id: String::new(),
                        reason: None,
                        lead: None,
                    },
                },
                |_| {},
            )
        });
        let receipt = "Saved as e7.";
        checked(
            timeout(Duration::from_secs(4), async {
                let first = request(&listener, None).await;
                let repeat = request(&listener, Some(receipt)).await;
                assert_eq!(first, repeat);
                let sent: Request = checked(serde_json::from_slice(&first));
                assert!(matches!(sent.call, Command::Stop { id, .. } if id.len() == 64));
                let response = checked(client.await);
                assert_eq!(response.exit, 0);
                assert_eq!(response.text, receipt);
            })
            .await,
        );
    });
}

async fn request(listener: &UnixListener, receipt: Option<&str>) -> Vec<u8> {
    let (peer, _) = checked(listener.accept().await);
    let (mut lines, command) = read_call(peer).await;
    if let Some(receipt) = receipt {
        checked(wire::write(lines.get_mut(), &Response::text(0, receipt)).await);
    }
    command
}

async fn read_call(peer: UnixStream) -> (BufReader<UnixStream>, Vec<u8>) {
    let mut lines = BufReader::new(peer);
    checked(
        wire::write(
            lines.get_mut(),
            &Greeting {
                protocol: 1,
                version: "test".into(),
            },
        )
        .await,
    );
    let mut hello = Vec::new();
    assert!(checked(lines.read_until(b'\n', &mut hello).await) > 0);
    assert_eq!(checked(serde_json::from_slice::<Hello>(&hello)).protocol, 1);
    let mut command = Vec::new();
    assert!(checked(lines.read_until(b'\n', &mut command).await) > 0);
    (lines, command)
}

#[test]
fn a_seat_command_with_no_process_does_not_start_one() {
    let (_dir, home) = home();
    for call_to_make in [
        Command::Join {
            word: "word".into(),
            family: None,
        },
        Command::Next {
            word: "word".into(),
            wait: false,
        },
        Command::Read {
            word: "word".into(),
            item: wire::ReadItem::Page(1),
        },
        Command::Say {
            code: "code".into(),
            head: vec!["pass".into()],
            body: String::new(),
        },
    ] {
        let answer = call(
            &home,
            Request {
                door: Source::Agent,
                call: call_to_make,
            },
            |_| {},
        );
        assert_eq!(answer.exit, 5);
        assert!(answer.text.ends_with("Run hall serve."), "{}", answer.text);
        assert!(!home.dir().join("serve.log").exists());
    }
}

#[test]
fn the_client_refuses_a_peer_of_a_different_user() {
    let (dir, _) = home();
    let home = checked(Home::new(dir.path(), geteuid().as_raw() + 1));
    let (peer, socket) = checked(Local::pair());
    checked(runtime()).block_on(async {
        assert!(matches!(connected(&home, socket), Err(Error::OtherUser)));
    });
    drop(peer);
}

#[test]
fn an_open_keeps_its_id_until_an_answer_confirms_the_save() {
    let (_dir, home) = home();
    let question = "Where shall we put the table?";
    let path = home.dir().to_path_buf();
    checked(runtime()).block_on(async {
        let listener = checked(UnixListener::bind(path.join("hall.sock")));
        let start = || {
            let home = checked(Home::new(&path, geteuid().as_raw()));
            tokio::task::spawn_blocking(move || {
                call(
                    &home,
                    Request {
                        door: Source::Agent,
                        call: Command::Open {
                            id: String::new(),
                            question: question.into(),
                            options: Vec::new(),
                            seats: 3,
                            width: 1,
                            ruling: false,
                            stay: false,
                            again: false,
                            families: Vec::new(),
                        },
                    },
                    |_| {},
                )
            })
        };
        checked(
            timeout(Duration::from_secs(4), async {
                let first = start();
                let (peer, _) = checked(listener.accept().await);
                let (mut peer, sent) = read_call(peer).await;
                let decoded: Request = checked(serde_json::from_slice(&sent));
                let Command::Open { id, .. } = decoded.call else {
                    panic!("No open call");
                };
                let files: Vec<_> = checked(fs::read_dir(&path))
                    .map(|entry| checked(entry).path())
                    .filter(|name| {
                        name.file_name()
                            .is_some_and(|name| name.to_string_lossy().starts_with(".open-"))
                    })
                    .collect();
                assert_eq!(files.len(), 1);
                assert_eq!(checked(fs::read_to_string(&files[0])), id);
                checked(wire::write(peer.get_mut(), &Response::text(5, "Not saved.")).await);
                assert_eq!(checked(first.await).exit, 5);
                assert!(files[0].exists());
                let second = start();
                assert_eq!(request(&listener, Some("Opened tabcd.")).await, sent);
                assert_eq!(checked(second.await).exit, 0);
                assert!(!files[0].exists());
            })
            .await,
        );
    });
}
