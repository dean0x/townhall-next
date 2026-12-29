use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};

use rustix::process::geteuid;
use tokio::io::{AsyncBufReadExt, AsyncReadExt};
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
fn each_command_has_its_reply_limit() {
    for (wait, seconds) in [(false, 15), (true, 110)] {
        let command = Command::Next {
            word: String::new(),
            wait,
        };
        assert_eq!(reply_timeout(&command), Duration::from_secs(seconds));
    }
    assert_eq!(reply_timeout(&Command::Serve {}), Duration::from_secs(15));
    let verify = Command::Verify { talk: None };
    assert_eq!(reply_timeout(&verify), Duration::from_secs(120));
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
                |_| Ok(()),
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
                protocol: 3,
                version: "test".into(),
            },
        )
        .await,
    );
    let mut hello = Vec::new();
    assert!(checked(lines.read_until(b'\n', &mut hello).await) > 0);
    assert_eq!(checked(serde_json::from_slice::<Hello>(&hello)).protocol, 3);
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
            |_| Ok(()),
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

/// Linux lets a client wait for a place, so only the Mac refuses it.
#[cfg(target_os = "macos")]
#[test]
fn a_client_waits_for_a_place_in_a_full_queue() {
    let (dir, home) = home();
    let listener = checked(std::os::unix::net::UnixListener::bind(
        dir.path().join("hall.sock"),
    ));
    let mut queue = Vec::new();
    while let Some(socket) = checked(home.connect()) {
        queue.push(socket);
        assert!(queue.len() < 1000, "The queue has no end.");
    }
    let accepts = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        checked(listener.accept());
        listener
    });
    assert!(checked(initial(&home, false, false)).is_some());

    // After the end of the process its socket refuses each client, so the wait has a limit.
    drop(checked(accepts.join()));
    let start = Instant::now();
    assert!(checked(initial(&home, false, false)).is_none());
    assert!(start.elapsed() < Duration::from_secs(3));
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
                            format: "decision".into(),
                            question: question.into(),
                            options: Vec::new(),
                            seats: 3,
                            width: Some(1),
                            groups: Some(2),
                            ruling: false,
                            stay: false,
                            again: false,
                            families: Vec::new(),
                        },
                    },
                    |_| Ok(()),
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

#[test]
fn a_process_with_another_protocol_gets_no_request() {
    for protocol in [2, 4] {
        check_protocol_refusal(protocol);
    }
}

fn check_protocol_refusal(protocol: u32) {
    let (_dir, home) = home();
    checked(runtime()).block_on(async {
        let listener = checked(UnixListener::bind(home.dir().join("hall.sock")));
        let client = tokio::task::spawn_blocking(move || {
            let call_to_make = Command::Stop {
                talk: "tabcd".into(),
                id: String::new(),
                reason: None,
                lead: None,
            };
            let request = Request {
                door: Source::Terminal,
                call: call_to_make,
            };
            call(&home, request, |_| Ok(()))
        });
        let work = async {
            let (mut peer, _) = checked(listener.accept().await);
            let greeting = serde_json::json!({"protocol":protocol,"version":"0.1.0"});
            checked(wire::write(&mut peer, &greeting).await);
            let mut sent = Vec::new();
            checked(peer.read_to_end(&mut sent).await);
            assert!(sent.is_empty());
            checked(client.await)
        };
        let answer = checked(timeout(Duration::from_secs(4), work).await);
        assert_eq!(answer.exit, 5);
        assert_eq!(
            answer.text,
            "Another version of hall still runs in the background. It ends one minute after its last work.\n\
             An open question is work too. Wait, then run the same command again.\n\
             Or run hall serve --stop in your own terminal. It saves each open question, and you can go on with it later."
        );
    });
}

#[test]
fn stop_uses_the_stable_hello_with_a_new_greeting() {
    let (_dir, home) = home();
    checked(runtime()).block_on(async {
        let listener = checked(UnixListener::bind(home.dir().join("hall.sock")));
        let client = tokio::task::spawn_blocking(move || {
            call(
                &home,
                Request {
                    door: Source::Terminal,
                    call: Command::ServeStop {},
                },
                |_| Ok(()),
            )
        });
        checked(
            timeout(Duration::from_secs(4), async {
                let (peer, _) = checked(listener.accept().await);
                let mut lines = BufReader::new(peer);
                checked(
                    wire::write(
                        lines.get_mut(),
                        &serde_json::json!({"protocol":73,"version":"new","extra":0}),
                    )
                    .await,
                );
                let mut hello = Vec::new();
                assert!(checked(lines.read_until(b'\n', &mut hello).await) > 0);
                let hello: serde_json::Value = checked(serde_json::from_slice(&hello));
                assert_eq!(hello["stop"]["door"], "terminal");
                checked(
                    wire::write(
                        lines.get_mut(),
                        &serde_json::json!({"exit":0,"text":"Stopped.","extra":0}),
                    )
                    .await,
                );
                assert_eq!(checked(client.await).exit, 0);
            })
            .await,
        );
    });
}

#[test]
fn serve_tries_again_if_the_first_peer_closes_without_a_greeting() {
    let (_dir, home) = home();
    checked(runtime()).block_on(async {
        let listener = checked(UnixListener::bind(home.dir().join("hall.sock")));
        let mut client = tokio::task::spawn_blocking(move || greet(&home));
        checked(
            timeout(Duration::from_secs(4), async {
                let (mut first, _) = checked(listener.accept().await);
                checked(first.shutdown().await);
                let mut sent = Vec::new();
                checked(first.read_to_end(&mut sent).await);
                assert!(sent.is_empty());
                let (mut second, _) = tokio::select! {
                    peer = listener.accept() => checked(peer),
                    _ = &mut client => panic!("Serve ended before the second greeting."),
                };
                checked(
                    wire::write(
                        &mut second,
                        &serde_json::json!({"protocol":3,"version":"new"}),
                    )
                    .await,
                );
                let mut hello = String::new();
                checked(BufReader::new(second).read_line(&mut hello).await);
                assert_eq!(hello, "{\"protocol\":3}\n");
                assert_eq!(checked(checked(client.await)).version, "new");
            })
            .await,
        );
    });
}

#[test]
fn a_peer_that_closed_before_the_greeting_counts_as_lost_contact() {
    let (_dir, home) = home();
    checked(runtime()).block_on(async {
        let listener = checked(UnixListener::bind(home.dir().join("hall.sock")));
        let socket = checked(Local::connect(home.dir().join("hall.sock")));
        let (peer, _) = checked(checked(
            timeout(Duration::from_secs(4), listener.accept()).await,
        ));
        drop(peer);
        let command = Command::ServeStop {};
        let attempt = Attempt {
            home: &home,
            bytes: b"",
            command: &command,
            start: false,
            apart: false,
        };
        assert!(
            checked(
                attempt
                    .send(socket, Duration::from_secs(4), None, &mut |_| Ok(()))
                    .await
            )
            .is_none()
        );
    });
    assert!(matches!(
        check_peer(&home, Err(io::ErrorKind::NotConnected.into())),
        Err(Error::Silent(_))
    ));
    for kind in [io::ErrorKind::PermissionDenied, io::ErrorKind::InvalidInput] {
        assert!(
            matches!(check_peer(&home, Err(kind.into())), Err(Error::Io { source, .. }) if source.kind() == kind)
        );
    }
}

#[test]
fn a_stop_with_lost_contact_reports_that_the_hall_is_not_open() {
    let (_dir, home) = home();
    checked(runtime()).block_on(async {
        let listener = checked(UnixListener::bind(home.dir().join("hall.sock")));
        let client = tokio::task::spawn_blocking(move || {
            call(
                &home,
                Request {
                    door: Source::Terminal,
                    call: Command::ServeStop {},
                },
                |_| Ok(()),
            )
        });
        checked(
            timeout(Duration::from_secs(4), async {
                let (peer, _) = checked(listener.accept().await);
                let mut lines = BufReader::new(peer);
                checked(
                    wire::write(
                        lines.get_mut(),
                        &Greeting {
                            protocol: 3,
                            version: "test".into(),
                        },
                    )
                    .await,
                );
                let mut hello = String::new();
                assert!(checked(lines.read_line(&mut hello).await) > 0);
                assert!(
                    checked(serde_json::from_str::<Hello>(&hello))
                        .stop
                        .is_some()
                );
                drop(listener);
                drop(lines);
            })
            .await,
        );
        let response = checked(checked(timeout(Duration::from_secs(4), client).await));
        assert_eq!(response.exit, 5);
        assert_eq!(
            response.text,
            "The hall is not open. There is nothing to stop."
        );
    });
}

#[test]
fn refused_contacts_double_up_to_one_second_and_stop_at_ten() {
    let start = Instant::now();
    assert_eq!(
        Retry::new(start, RETRY, Duration::ZERO).delay(start),
        Some(Duration::from_millis(5))
    );
    let mut retry = Retry::new(start, RETRY, Duration::from_millis(45));
    let mut now = start + Duration::from_millis(1000);
    for ms in [50, 100, 200, 400, 800, 1000, 1000] {
        let delay = Duration::from_millis(ms);
        assert_eq!(retry.delay(now), Some(delay));
        now += delay;
    }
    let almost = start + Duration::from_millis(9981);
    assert_eq!(retry.delay(almost), Some(Duration::from_millis(19)));
    assert_eq!(retry.delay(start + Duration::from_secs(10)), None);
}

#[test]
fn again_groups_and_width_name_another_pending_file() {
    let (dir, home) = home();
    let args = |again, groups, width| {
        checked(wire::encode(&Command::Open {
            id: String::new(),
            format: "decision".into(),
            question: "Which room?".into(),
            options: Vec::new(),
            seats: 3,
            width,
            groups,
            ruling: false,
            stay: false,
            again,
            families: Vec::new(),
        }))
    };
    let first = checked(pending::Open::hold(&home, &args(false, None, None)));
    let again = checked(pending::Open::hold(&home, &args(true, None, None)));
    let groups = checked(pending::Open::hold(&home, &args(false, Some(2), None)));
    let width = checked(pending::Open::hold(&home, &args(false, None, Some(5))));
    assert_ne!(first.id, again.id);
    assert_ne!(first.id, groups.id);
    assert_ne!(first.id, width.id);
    assert_eq!(checked(fs::read_dir(dir.path())).count(), 4);
    // The request has only what the person gave. The process sets the rest.
    let bytes = checked(String::from_utf8(args(false, None, None)));
    assert!(!bytes.contains("groups") && !bytes.contains("width"));
    // A repeat after a lost answer finds its file.
    let id = first.id.clone();
    drop(first);
    let repeat = checked(pending::Open::hold(&home, &args(false, None, None)));
    assert_eq!(id, repeat.id);
}

#[test]
fn an_open_keeps_its_request_file_when_the_words_file_is_missing() {
    let (_dir, home) = home();
    let path = home.dir().to_path_buf();
    checked(runtime()).block_on(async {
        let listener = checked(UnixListener::bind(path.join("hall.sock")));
        let call = Command::Open {
            id: String::new(),
            format: "decision".into(),
            question: "Which room?".into(),
            options: Vec::new(),
            seats: 3,
            width: Some(1),
            groups: None,
            ruling: false,
            stay: false,
            again: false,
            families: Vec::new(),
        };
        let worker = tokio::task::spawn_blocking(move || {
            super::call(
                &home,
                Request {
                    door: Source::Agent,
                    call,
                },
                |_| Ok(()),
            )
        });
        checked(
            timeout(Duration::from_secs(4), async {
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
                let mut response = Response::text(0, "Opened tabcd.");
                response.data = Some(serde_json::json!({"words_saved": false}));
                checked(wire::write(peer.get_mut(), &response).await);
                assert_eq!(checked(worker.await).exit, 0);
                assert_eq!(checked(fs::read_to_string(&files[0])), id);
            })
            .await,
        );
    });
}

#[test]
fn an_agent_command_sends_the_request_id_that_a_terminal_command_kept() {
    let (_dir, home) = home();
    let path = home.dir().to_path_buf();
    checked(runtime()).block_on(async {
        let listener = checked(UnixListener::bind(path.join("hall.sock")));
        let mut ids = Vec::new();
        // The first answer says that the words file was not saved.
        for (door, saved) in [(Source::Terminal, false), (Source::Agent, true)] {
            let home = checked(Home::new(&path, geteuid().as_raw()));
            let call = Command::Open {
                id: String::new(),
                format: "decision".into(),
                question: "Which room?".into(),
                options: Vec::new(),
                seats: 3,
                width: None,
                groups: None,
                ruling: false,
                stay: false,
                again: false,
                families: Vec::new(),
            };
            let worker = tokio::task::spawn_blocking(move || {
                super::call(&home, Request { door, call }, |_| Ok(()))
            });
            let id = checked(
                timeout(Duration::from_secs(4), async {
                    let (peer, _) = checked(listener.accept().await);
                    let (mut peer, sent) = read_call(peer).await;
                    let decoded: Request = checked(serde_json::from_slice(&sent));
                    let Command::Open { id, .. } = decoded.call else {
                        panic!("No open call");
                    };
                    let mut response = Response::text(0, "Opened tabcd.");
                    response.data = Some(serde_json::json!({"words_saved": saved}));
                    checked(wire::write(peer.get_mut(), &response).await);
                    checked(worker.await);
                    id
                })
                .await,
            );
            ids.push(id);
        }
        assert_eq!(ids[0], ids[1]);
    });
}

#[test]
fn a_lost_silent_act_goes_out_again_only_with_its_place() {
    let place = wire::At {
        run: 0,
        step: 1,
        lap: 1,
        order: 0,
    };
    for at in [None, Some(place)] {
        let (_dir, home) = home();
        checked(runtime()).block_on(async {
            let listener = checked(UnixListener::bind(home.dir().join("hall.sock")));
            let client = tokio::task::spawn_blocking(move || {
                let call_to_make = Command::Silent {
                    talk: "tabcd".into(),
                    seat: hall_core::entry::SeatId::new(3).unwrap(),
                    at,
                    lead: None,
                };
                let request = Request {
                    door: Source::Terminal,
                    call: call_to_make,
                };
                call(&home, request, |_| Ok(()))
            });
            let response = checked(
                timeout(Duration::from_secs(4), async {
                    let first = request(&listener, None).await;
                    if at.is_some() {
                        assert_eq!(first, request(&listener, Some("Saved as e7.")).await);
                    }
                    checked(client.await)
                })
                .await,
            );
            let expected = match at {
                None => (5, "Not known if saved. Run hall due tabcd."),
                Some(_) => (0, "Saved as e7."),
            };
            assert_eq!((response.exit, response.text.as_str()), expected);
        });
    }
}
