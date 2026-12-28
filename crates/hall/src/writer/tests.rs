use rusqlite::params;

use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::sync::atomic::{AtomicU64, Ordering};

use hall_core::check::{Numbers, row_bytes};
use hall_core::engine::Refusal;
use hall_core::entry::{Data, Draft, Row};
use hall_core::talk::{Outcome, Payload, Shown};

#[cfg(debug_assertions)]
use super::start_for_test as start;
use super::*;

fn home() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
    (root, home)
}

fn clock() -> (Clock, Arc<AtomicU64>) {
    let seconds = Arc::new(AtomicU64::new(0));
    let time = seconds.clone();
    let now = Instant::now();
    let clock = Clock {
        awake: Box::new(move || now + Duration::from_secs(time.load(Ordering::SeqCst))),
        wall: Box::new(|| UNIX_EPOCH + Duration::from_millis(7)),
    };
    (clock, seconds)
}

fn ample(_: &Path) -> io::Result<u64> {
    Ok(100 * 1024 * 1024)
}
fn below(_: &Path) -> io::Result<u64> {
    Ok(67_108_863)
}
fn at_limit(_: &Path) -> io::Result<u64> {
    Ok(67_108_864)
}

fn session(home: PathBuf, clock: Clock) -> Session {
    let store = Store::open(&home, owner()).unwrap();
    Session::load(home, owner(), store, clock, ample, Hooks::default()).unwrap()
}

fn rid(value: &str) -> RequestId {
    RequestId::new(value.into()).unwrap()
}

fn opening(request: &str, question: &str) -> Request {
    Request::Open(NewTalk {
        id: rid(request),
        format: "decision".into(),
        question: question.into(),
        options: vec!["One road".into(), "Another road".into()],
        seats: 3,
        groups: 1,
        width: 3,
        ruling: false,
        stay: false,
        again: false,
        door: Door::Cli,
        families: vec![("oak".into(), 1)],
    })
}

fn target(id: &TalkId, call: Call) -> Request {
    Request::Talk {
        id: id.clone(),
        call,
    }
}

fn job(request: Request) -> Job {
    Job {
        size: request.size().unwrap(),
        request,
        reply: None,
        priority: false,
    }
}

fn submit(session: &mut Session, request: Request) -> Response {
    session.process(&[job(request)]).unwrap().0.pop().unwrap()
}

fn opened(response: Response) -> Opened {
    match response.unwrap() {
        Answered::Opened(opened) => opened,
        _ => panic!("no open receipt"),
    }
}

fn act(response: Response) -> Reply {
    match response.unwrap() {
        Answered::Act(reply, _) => reply,
        _ => panic!("no act receipt"),
    }
}

fn stop(id: &TalkId, request: &str) -> Request {
    target(
        id,
        Call::Stop {
            id: rid(request),
            actor: Control::Terminal,
            reason: None,
        },
    )
}

fn order(id: &TalkId, request: &str, text: &str) -> Request {
    target(
        id,
        Call::Order {
            id: rid(request),
            actor: Control::Terminal,
            text: text.into(),
            from: None,
            retire: None,
        },
    )
}

fn reopen(id: &TalkId, from: &str) -> Request {
    target(
        id,
        Call::Order {
            id: rid("reopen"),
            actor: Control::Terminal,
            text: "Check the route again.".into(),
            from: Some(from.into()),
            retire: None,
        },
    )
}

fn too_few(session: &mut Session, seconds: &AtomicU64) -> TalkId {
    let id = opened(submit(session, opening("short", "Which road?"))).id;
    seconds.store(1_000, Ordering::SeqCst);
    assert_eq!(
        act(submit(session, target(&id, Call::Limit))),
        Reply::Unchanged
    );
    assert!(!session.state.open.contains_key(&id));
    id
}

fn seat(n: u16) -> SeatId {
    SeatId::new(n).unwrap()
}

fn code(session: &Session, id: &TalkId, n: u16) -> String {
    let active = &session.state.open[id];
    active
        .saved
        .talk
        .card(MAIN, seat(n), &active.saved.key, false)
        .unwrap()
        .code
        .unwrap()
}

fn say(id: &TalkId, code: String, words: &str) -> Request {
    target(
        id,
        Call::Say {
            code,
            door: Door::Relay,
            answer: Answer::Relay(words.into()),
        },
    )
}

#[test]
fn due_uses_awake_time_across_replay() {
    let (_root, home) = home();
    let (before_clock, before_time) = clock();
    let mut before = session(home.clone(), before_clock);
    let id = opened(submit(&mut before, opening("one", "Which road?"))).id;
    let code = code(&before, &id, 1);
    before_time.store(20, Ordering::SeqCst);
    assert_eq!(
        act(submit(&mut before, say(&id, code, "fact\nIt rained."))),
        saved(5)
    );
    drop(before);

    let (after_clock, after_time) = clock();
    after_time.store(30_000, Ordering::SeqCst);
    let after = session(home, after_clock);
    let active = &after.state.open[&id];
    let now = (after.clock.awake)();
    assert_eq!(
        active.remaining(now),
        Some((Duration::from_secs(880), Ends::Step))
    );
    assert_eq!(
        active.remaining(now + Duration::from_secs(3)),
        Some((Duration::from_secs(877), Ends::Step))
    );
    let mut frozen = active.clone();
    frozen.frozen = true;
    assert_eq!(frozen.remaining(now), None);
}

#[test]
fn the_earlier_talk_limit_bounds_due() {
    let (_root, home) = home();
    let (clock, _) = clock();
    let mut session = session(home, clock);
    let id = opened(submit(&mut session, opening("one", "Which road?"))).id;
    let mut active = session.state.open[&id].clone();
    let saved = &active.saved;
    let mut talk = Talk::new(id, saved.talk.format().clone());
    for entry in saved.talk.entries() {
        let mut row = entry.row.clone();
        if let Payload::Open(roster) = &mut row.data.value {
            roster.run_limit = Duration::from_secs(30);
        }
        Planned {
            n: entry.n,
            draft: Draft {
                row,
                body: entry.body.clone(),
            },
        }
        .apply(&mut talk)
        .unwrap();
    }
    active.saved = Arc::new(Loaded {
        talk,
        key: saved.key,
        ended: false,
    });
    assert_eq!(
        active.remaining(active.anchor + Duration::from_secs(7)),
        Some((Duration::from_secs(23), Ends::Talk))
    );
}

fn saved(n: u64) -> Reply {
    Reply::Saved(EntryNo::new(n).unwrap())
}

#[test]
fn repeats_give_the_first_receipt_even_after_an_end() {
    let (_root, home) = home();
    let mut session = session(home, clock().0);
    let opened_talk = opened(submit(&mut session, opening("open-1", "Which road?")));
    let id = opened_talk.id;
    assert_eq!(opened_talk.entry.get(), 1);
    let code = code(&session, &id, 1);
    assert_eq!(
        act(submit(
            &mut session,
            say(&id, code.clone(), "fact\nThe south road is dry.")
        )),
        saved(5)
    );
    let first_order = act(submit(
        &mut session,
        order(&id, "control-1", "Use a dry road."),
    ));
    assert!(matches!(first_order, Reply::Ordered { entry, .. } if entry.get() == 6));
    assert_eq!(
        act(submit(&mut session, stop(&id, "control-1"))),
        Reply::Refused(Refusal::Form)
    );
    assert_eq!(act(submit(&mut session, stop(&id, "control-2"))), saved(7));
    assert!(!session.state.open.contains_key(&id));
    assert_eq!(act(submit(&mut session, stop(&id, "control-2"))), saved(7));
    assert_eq!(
        act(submit(
            &mut session,
            order(&id, "control-1", "Use the coast.")
        )),
        first_order
    );
    assert_eq!(
        act(submit(
            &mut session,
            say(&id, code, "fact\nThe north road is dry.")
        )),
        saved(5)
    );
    let repeat = opened(submit(&mut session, opening("open-1", "Which path?")));
    assert_eq!(repeat.id, id);
    assert_eq!(repeat.entry.get(), 1);
    assert_eq!(repeat.lead, opened_talk.lead);
}

#[test]
fn a_bad_act_does_not_stop_valid_acts_in_the_batch() {
    let (_root, home) = home();
    let mut session = session(home.clone(), clock().0);
    let id = opened(submit(&mut session, opening("a", "Which road?"))).id;
    let jobs = [
        job(say(
            &id,
            code(&session, &id, 1),
            "fact\nOne source saw rain.",
        )),
        job(say(&id, "wrong".into(), "fact\nThe road is wet.")),
        job(say(
            &id,
            code(&session, &id, 2),
            "fact\nAnother source saw ice.",
        )),
    ];
    let (replies, _, _) = session.process(&jobs).unwrap();
    let replies = replies.into_iter().map(act).collect::<Vec<_>>();
    assert_eq!(replies, [saved(5), Reply::Refused(Refusal::Code), saved(6)]);
    let live = &session.state.open[&id].saved.talk;
    let disk = Store::reader(&home, owner())
        .unwrap()
        .replay(&id)
        .unwrap()
        .unwrap();
    assert!(live == &disk.talk);
}

fn log_rows(home: &Path) -> i64 {
    Store::reader(home, owner())
        .unwrap()
        .db
        .query_row("SELECT count(*) FROM entry", [], |row| row.get(0))
        .unwrap()
}

fn word_files(home: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fs::read_dir(home)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "words"))
        .map(|path| {
            let content = fs::read(&path).unwrap();
            (path, content)
        })
        .collect()
}

fn next(id: &TalkId, n: u16) -> Request {
    target(
        id,
        Call::Show {
            seat: seat(n),
            door: Door::Cli,
            ask: Ask::Next {
                wait: false,
                relay: false,
            },
        },
    )
}

fn ended_card(session: &mut Session, id: &TalkId, seat: u16) -> String {
    let Ok(Answered::View(view)) = submit(session, next(id, seat)) else {
        panic!("No card for the ended talk.");
    };
    assert!(view.text.contains("This talk ended: STOPPED."));
    view.text
}

fn end(session: &mut Session, request: &str, question: &str) -> TalkId {
    let id = opened(submit(session, opening(request, question))).id;
    assert!(matches!(
        act(submit(session, stop(&id, "stop"))),
        Reply::Saved(_)
    ));
    id
}

#[test]
fn many_cards_replay_an_ended_talk_once_after_startup() {
    let (_root, home) = home();
    let id = {
        let mut writer = session(home.clone(), clock().0);
        end(&mut writer, "first", "Which road?")
    };
    let mut writer = session(home, clock().0);
    for _ in 0..12 {
        ended_card(&mut writer, &id, 1);
    }
    assert_eq!(writer.replays.get(), 1);
    assert!(writer.state.open.is_empty());
}

#[test]
fn the_oldest_ended_talk_leaves_memory_and_replays_the_same_card() {
    let (_root, home) = home();
    let mut writer = session(home, clock().0);
    let oldest = end(&mut writer, "first", "Which road?");
    let before = ended_card(&mut writer, &oldest, 1);
    assert_eq!(writer.replays.get(), 0);
    let saved = end(&mut writer, "second", "Which hill?");
    for n in 0..31 {
        end(
            &mut writer,
            &format!("road-{n}"),
            &format!("Which road {n}?"),
        );
    }
    ended_card(&mut writer, &saved, 1);
    assert_eq!(writer.replays.get(), 0);
    assert_eq!(ended_card(&mut writer, &oldest, 1), before);
    assert_eq!(writer.replays.get(), 1);
}

#[test]
fn the_row_limit_evicts_the_oldest_ended_talk() {
    let (_root, home) = home();
    let mut writer = session(home, clock().0);
    let ids = [
        ("a", "Which road?"),
        ("b", "Which bridge?"),
        ("c", "Which hill?"),
    ]
    .map(|(request, question)| end(&mut writer, request, question));
    let talks = ids.each_ref().map(|id| writer.ended.get(id).unwrap());
    let mut ended = Ended::default();
    ended.insert(&talks[0], 50_000);
    ended.insert(&talks[1], 50_000);
    assert!(ended.get(&ids[0]).is_some());
    ended.insert(&talks[2], 1);
    assert!(ended.get(&ids[0]).is_none());
    assert!(ended.get(&ids[1]).is_some());
    assert!(ended.get(&ids[2]).is_some());
    assert_eq!(ended.rows, 50_001);
}

#[cfg(debug_assertions)]
#[test]
fn a_failed_commit_drops_the_ended_talk_from_memory() {
    let (_root, home) = home();
    let mut writer = session(home.clone(), clock().0);
    let id = end(&mut writer, "first", "Which bridge?");
    assert_eq!(writer.replays.get(), 0);
    writer.hooks.commit = Some(Box::new(|stage| stage == CommitStage::AfterCommit));
    let before = log_rows(&home);
    let first = ended_card(&mut writer, &id, 2);
    assert_eq!(log_rows(&home), before + 1);
    assert_eq!(writer.replays.get(), 0);
    writer.hooks.commit = None;
    assert_eq!(ended_card(&mut writer, &id, 2), first);
    assert_eq!(writer.replays.get(), 1);
    assert_eq!(log_rows(&home), before + 1);
}

fn replay_matches(session: &Session) {
    let reader = Store::reader(&session.home, owner()).unwrap();
    for (id, active) in &session.state.open {
        assert!(
            active.saved.talk == reader.replay(id).unwrap().unwrap().talk,
            "{id:?}"
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_mixed_batch_publishes_only_replayed_writes_after_a_commit_error() {
    for stage in [CommitStage::BeforeCommit, CommitStage::AfterCommit] {
        let (_root, home) = home();
        let mut session = session(home.clone(), clock().0);
        let ids = [
            ("road", "Which road?"),
            ("bridge", "Which bridge?"),
            ("hill", "Which hill?"),
        ]
        .map(|(id, question)| opened(submit(&mut session, opening(id, question))).id);
        let [a, b, c] = &ids;
        let before = word_files(&home);
        let count = log_rows(&home);
        let act_code = code(&session, a, 1);
        let jobs = [
            job(opening("new", "Which street?")),
            job(say(a, act_code.clone(), "fact\nOne road is clear.")),
            job(order(b, "order", "Check the east bridge.")),
            job(stop(c, "stop")),
            job(next(a, 2)),
        ];
        session.hooks.commit = Some(Box::new(move |now| now == stage));
        let (answers, recovered, _) = session.process(&jobs).unwrap();
        assert!(recovered);
        let [open_reply, act_reply, order_reply, stop_reply, next_reply]: [Response; 5] = answers
            .try_into()
            .unwrap_or_else(|_| panic!("Wrong answer count."));
        replay_matches(&session);
        session.hooks.commit = None;

        if stage == CommitStage::BeforeCommit {
            for reply in [open_reply, act_reply, order_reply, next_reply] {
                assert!(matches!(reply, Err(Error::NotSaved)));
            }
            assert!(matches!(stop_reply, Err(Error::StopNotSaved)));
            assert_eq!(log_rows(&home), count);
            assert_eq!(session.state.open.len(), 3);
            assert_eq!(word_files(&home), before);
            assert_eq!(
                act(submit(
                    &mut session,
                    say(a, act_code.clone(), "fact\nOne road is clear.")
                )),
                saved(5)
            );
        } else {
            let new = opened(open_reply);
            assert!(new.words_saved);
            assert!(matches!(act(act_reply), Reply::Saved(_)));
            assert!(matches!(act(order_reply), Reply::Ordered { .. }));
            assert!(matches!(act(stop_reply), Reply::Saved(_)));
            assert!(matches!(next_reply, Ok(Answered::View(_))));
            assert!(!session.state.open.contains_key(c));
            let disk = Store::reader(&home, owner()).unwrap();
            assert!(disk.replay(c).unwrap().unwrap().ended);
            assert_eq!(word_files(&home).len(), before.len() + 1);
            assert!(words_path(&home, &new.id).is_file());
            assert!(log_rows(&home) > count);
            let second = code_for_second(&session, a);
            assert!(matches!(act(submit(&mut session, second)), Reply::Saved(_)));
        }
        let count = log_rows(&home);
        assert_eq!(
            act(submit(
                &mut session,
                say(a, act_code, "fact\nOne road is clear.")
            )),
            saved(5)
        );
        assert_eq!(log_rows(&home), count);
    }
}

#[test]
fn a_refused_open_does_not_stop_a_valid_open_in_the_same_batch() {
    let (_root, home) = home();
    let mut session = session(home.clone(), clock().0);
    let first = opened(submit(&mut session, opening("old", "Which road?")));
    let jobs = [
        job(opening("duplicate", "Which road?")),
        job(opening("new", "Which bridge?")),
    ];
    let (mut answers, recovered, _) = session.process(&jobs).unwrap();
    assert!(!recovered);
    let second = opened(answers.pop().unwrap());
    assert!(matches!(answers.pop(), Some(Err(Error::Duplicate(id))) if id == first.id));
    assert_eq!(word_files(&home).len(), 2);
    assert_eq!(log_rows(&home), 8);
    let request = code_for_second(&session, &second.id);
    assert_eq!(act(submit(&mut session, request)), saved(5));
    replay_matches(&session);
}

#[test]
fn a_full_database_refuses_the_batch_and_keeps_earlier_acts() {
    let (_root, home) = home();
    let mut writer = session(home.clone(), clock().0);
    let id = opened(submit(&mut writer, opening("old", "Which road?"))).id;
    let earlier = say(&id, code(&writer, &id, 1), "fact\nThe north road is clear.");
    assert_eq!(act(submit(&mut writer, earlier)), saved(5));
    let before = log_rows(&home);
    let words = word_files(&home);
    let second = code_for_second(&writer, &id);
    let Request::Open(mut large) = opening("new", "Which ferry?") else {
        panic!()
    };
    large.options = (0..12)
        .map(|i| format!("Ferry {i}. {}", "Long route. ".repeat(31)))
        .collect();
    let large = Request::Open(large);
    {
        let mut store = writer.store.take().unwrap();
        let pages: i64 = store
            .db
            .pragma_query_value(None, "page_count", |r| r.get(0))
            .unwrap();
        let capped: i64 = store
            .db
            .pragma_update_and_check(None, "max_page_count", pages, |r| r.get(0))
            .unwrap();
        assert_eq!(capped, pages);
        let tx = store.db.transaction().unwrap();
        let mut ended = Ended::default();
        let small = writer
            .prepare(&tx, &writer.state, &mut ended, &second, false)
            .unwrap();
        append(&tx, &small).unwrap();
        let oversized = writer
            .prepare(&tx, &writer.state, &mut ended, &large, false)
            .unwrap();
        assert!(
            matches!(append(&tx, &oversized), Err(store::Error::Sql(error))
            if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull))
        );
        drop(tx);
        writer.store = Some(store);
    }
    let jobs = [job(second), job(large), job(stop(&id, "stop"))];
    let (answers, recovered, _) = writer.process(&jobs).unwrap();
    assert!(recovered);
    for (answer, expected) in
        answers
            .into_iter()
            .zip([Error::NotSaved, Error::NotSaved, Error::StopNotSaved])
    {
        assert!(matches!(answer, Err(error) if error == expected && error.exit() == 5));
    }
    assert_eq!(log_rows(&home), before);
    assert_eq!(word_files(&home), words);
    replay_matches(&writer);
    drop(writer);

    let mut writer = session(home.clone(), clock().0);
    let old = writer.state.open[&id]
        .saved
        .talk
        .entry(EntryNo::new(5).unwrap())
        .unwrap();
    assert_eq!(old.body.as_deref(), Some("The north road is clear."));
    let request = code_for_second(&writer, &id);
    assert_eq!(act(submit(&mut writer, request)), saved(6));
    assert_eq!(log_rows(&home), before + 1);
    assert!(matches!(
        act(submit(&mut writer, stop(&id, "stop"))),
        Reply::Saved(_)
    ));
    assert!(
        Store::reader(&home, owner())
            .unwrap()
            .replay(&id)
            .unwrap()
            .unwrap()
            .ended
    );
}

#[cfg(debug_assertions)]
#[test]
fn failed_commit_restores_the_anchor_and_another_write_works() {
    let (_root, home) = home();
    let (clock, seconds) = clock();
    let mut session = session(home.clone(), clock);
    let id = opened(submit(&mut session, opening("a", "Which road?"))).id;
    let before = session.state.open[&id].anchor;
    let code = code(&session, &id, 1);
    seconds.store(5, Ordering::SeqCst);
    session.hooks.commit = Some(Box::new(|stage| stage == CommitStage::BeforeCommit));
    assert!(matches!(
        submit(&mut session, say(&id, code.clone(), "fact\nIt rained.")),
        Err(Error::NotSaved)
    ));
    let live = &session.state.open[&id];
    assert_eq!(live.anchor, before);
    let disk = Store::reader(&home, owner())
        .unwrap()
        .replay(&id)
        .unwrap()
        .unwrap();
    assert!(live.saved.talk == disk.talk);
    assert_eq!(disk.talk.entries().count(), 4);
    session.hooks.commit = None;
    seconds.store(7, Ordering::SeqCst);
    assert_eq!(
        act(submit(&mut session, say(&id, code, "fact\nIt rained."))),
        saved(5)
    );
    assert_eq!(
        session.state.open[&id]
            .saved
            .talk
            .time_used(MAIN)
            .unwrap()
            .0,
        Duration::from_secs(7)
    );
}

#[cfg(debug_assertions)]
#[test]
fn a_commit_with_a_lost_answer_reports_the_saved_act_and_open() {
    let (_root, home) = home();
    let mut session = session(home.clone(), clock().0);
    session.hooks.commit = Some(Box::new(|stage| stage == CommitStage::AfterCommit));
    let opened_talk = opened(submit(&mut session, opening("a", "Which road?")));
    assert!(opened_talk.words_saved);
    let id = opened_talk.id;
    let code = code(&session, &id, 1);
    assert_eq!(
        act(submit(&mut session, say(&id, code, "fact\nIt rained."))),
        saved(5)
    );
    let disk = Store::reader(&home, owner())
        .unwrap()
        .replay(&id)
        .unwrap()
        .unwrap();
    assert!(session.state.open[&id].saved.talk == disk.talk);
}

#[cfg(debug_assertions)]
#[test]
fn recovery_does_not_confirm_a_saved_row_with_an_incomplete_checkpoint() {
    let (_root, home) = home();
    let mut writer = session(home.clone(), clock().0);
    let id = opened(submit(&mut writer, opening("a", "Which road?"))).id;
    let reader = Store::reader(&home, owner()).unwrap();
    let snapshot = reader.db.unchecked_transaction().unwrap();
    let rows = |db: &Connection| {
        db.query_row("SELECT count(*) FROM entry", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(rows(&snapshot), 4);
    assert!(matches!(
        submit(&mut writer, next(&id, 1)),
        Ok(Answered::View(_))
    ));
    assert_eq!(rows(&snapshot), 4);

    let jobs = [job(opening("a", "Which road?")), job(next(&id, 2))];
    writer.hooks.commit = Some(Box::new(|stage| stage == CommitStage::BeforeCommit));
    let (answers, recovered, _) = writer.process(&jobs).unwrap();
    assert!(recovered);
    assert!(matches!(
        answers.as_slice(),
        [Ok(Answered::Opened(_)), Err(Error::NotSaved)]
    ));
    assert_eq!(log_rows(&home), 5);

    writer.hooks.commit = Some(Box::new(|stage| stage == CommitStage::AfterCommit));
    assert!(matches!(
        writer.process(&jobs),
        Err(store::Error::Checkpoint)
    ));
    assert_eq!(writer.state.open[&id].saved.talk.entries().count(), 5);
    assert_eq!(log_rows(&home), 6);
}

#[cfg(debug_assertions)]
#[tokio::test]
async fn a_lost_store_gives_all_waiters_exit_five() {
    let (_root, home) = home();
    let (release, wait) = mpsc::sync_channel(1);
    let (entered, boundary) = oneshot::channel();
    let mut entered = Some(entered);
    let file = home.join("hall.db");
    let hooks = Hooks {
        commit: Some(Box::new(move |stage| {
            if stage == CommitStage::BeforeCommit {
                entered.take().unwrap().send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(2)).unwrap();
                fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
                true
            } else {
                false
            }
        })),
    };
    let (writer, thread) = start(home, owner(), clock().0, ample, hooks).unwrap();
    let first = writer.try_submit(opening("a", "Which road?")).unwrap();
    tokio::time::timeout(Duration::from_secs(2), boundary)
        .await
        .unwrap()
        .unwrap();
    assert!(writer.subscribe().borrow().open.is_empty());
    let waiting = writer.try_submit(opening("b", "Which trail?")).unwrap();
    release.send(()).unwrap();
    for receipt in [first, waiting] {
        let reply = tokio::time::timeout(Duration::from_secs(2), receipt)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(reply, Err(Error::Offline)));
        assert_eq!(Error::Offline.exit(), 5);
    }
    assert!(writer.subscribe().borrow().offline);
    let reason = thread.join().unwrap().unwrap_err().to_string();
    assert_eq!(
        reason,
        "The writer could not open a private store. Run hall serve."
    );
}

#[test]
fn below_the_disk_limit_only_orders_stops_and_closes_change_the_log() {
    let (_root, home) = home();
    let (clock, seconds) = clock();
    let mut session = session(home, clock);
    session.disk = at_limit;
    let first = opened(submit(&mut session, opening("a", "Which road?"))).id;
    let second = opened(submit(&mut session, opening("b", "Which path?"))).id;
    let code = code(&session, &first, 1);
    assert_eq!(
        act(submit(&mut session, say(&first, code, "fact\nIt rained."))),
        saved(5)
    );
    session.disk = below;
    assert!(matches!(
        submit(&mut session, opening("c", "Which route?")),
        Err(Error::Disk)
    ));
    let rejected = code_for_second(&session, &first);
    assert!(matches!(submit(&mut session, rejected), Err(Error::Disk)));
    let show = target(
        &first,
        Call::Show {
            seat: seat(1),
            door: Door::Cli,
            ask: Ask::Next {
                wait: false,
                relay: false,
            },
        },
    );
    assert!(matches!(submit(&mut session, show), Err(Error::NotShown)));
    assert!(matches!(
        act(submit(
            &mut session,
            order(&first, "order", "Use a dry road.")
        )),
        Reply::Ordered { .. }
    ));
    assert_eq!(act(submit(&mut session, stop(&second, "stop"))), saved(5));
    seconds.store(1000, Ordering::SeqCst);
    assert_eq!(
        act(submit(&mut session, target(&first, Call::Limit))),
        Reply::Unchanged
    );
    let disk = session
        .store
        .as_ref()
        .unwrap()
        .replay(&first)
        .unwrap()
        .unwrap();
    assert_eq!(disk.talk.entries().count(), 8);
    assert_eq!(
        disk.talk.result(MAIN).unwrap().outcome,
        Some(Outcome::TooFew)
    );
    assert!(
        disk.talk
            .entries()
            .any(|e| matches!(&e.row.data.value, Payload::Close(c) if c.timed_out))
    );
}

#[test]
fn free_bytes_uses_the_fragment_size() {
    let (_root, home) = home();
    let mut stat = rustix::fs::statvfs(&home).unwrap();
    stat.f_bavail = 17;
    stat.f_frsize = 512;
    stat.f_bsize = 4096;
    assert_eq!(free_bytes(&stat).unwrap(), 8_704);
}

#[test]
fn a_disk_check_error_refuses_new_talks() {
    let (_root, home) = home();
    let mut writer = session(home, clock().0);
    writer.disk = |_| Err(io::ErrorKind::PermissionDenied.into());
    assert!(matches!(
        submit(&mut writer, opening("a", "Which road?")),
        Err(Error::Disk)
    ));
}

#[test]
fn low_space_permits_step_starts_but_not_joins_or_rulings() {
    let (_root, home) = home();
    let (clock, seconds) = clock();
    let mut writer = session(home, clock);
    let Request::Open(mut request) = opening("a", "Which road?") else {
        panic!()
    };
    request.ruling = true;
    let id = opened(submit(&mut writer, Request::Open(request))).id;
    let fact = |writer: &Session, n| say(&id, code(writer, &id, n), "fact\nThe road is dry.");
    for n in 1..=2 {
        let request = fact(&writer, n);
        assert!(matches!(act(submit(&mut writer, request)), Reply::Saved(_)));
    }
    writer.disk = below;
    let join = target(
        &id,
        Call::Join {
            seat: seat(3),
            family: None,
            door: Door::Relay,
        },
    );
    assert!(matches!(submit(&mut writer, join), Err(Error::Disk)));
    seconds.store(1_000, Ordering::SeqCst);
    assert_eq!(
        act(submit(&mut writer, target(&id, Call::Limit))),
        Reply::Unchanged
    );
    let disk = |writer: &Session| writer.store.as_ref().unwrap().replay(&id).unwrap().unwrap();
    assert_eq!(disk(&writer).talk.current(MAIN).unwrap().0.step, 2);

    let send = |writer: &mut Session, n, body| {
        let request = say(&id, code(writer, &id, n), body);
        assert!(matches!(act(submit(writer, request)), Reply::Saved(_)));
    };
    writer.disk = ample;
    for n in 1..=3 {
        send(&mut writer, n, "pass");
    }
    send(&mut writer, 1, "score A=8 B=3");
    writer.disk = below;
    assert!(matches!(
        act(submit(&mut writer, order(&id, "order", "Check the route."))),
        Reply::Ordered {
            restart: Some(3),
            ..
        }
    ));
    let current = disk(&writer);
    assert_eq!(current.talk.current(MAIN).unwrap().0.step, 3);
    assert!(matches!(
        current.talk.entries().next_back().unwrap().row.data.value,
        Payload::Start(_)
    ));

    writer.disk = ample;
    for answer in ["score A=8 B=3", "pass", "score A=8 B=3"] {
        for n in 1..=3 {
            send(&mut writer, n, answer);
        }
    }
    let rule = || {
        target(
            &id,
            Call::Rule {
                id: rid("rule"),
                actor: Control::Terminal,
                run: 1,
                choice: OptionId::parse("A"),
                reason: "Follow the votes.".into(),
            },
        )
    };
    writer.disk = below;
    assert!(matches!(submit(&mut writer, rule()), Err(Error::Disk)));
    writer.disk = ample;
    assert!(matches!(act(submit(&mut writer, rule())), Reply::Saved(_)));
}

fn code_for_second(session: &Session, id: &TalkId) -> Request {
    say(id, code(session, id, 2), "fact\nA second source saw ice.")
}

#[cfg(debug_assertions)]
#[test]
fn an_unsaved_stop_freezes_the_talk_without_a_stopped_receipt() {
    let (_root, home) = home();
    let mut session = session(home, clock().0);
    let id = opened(submit(&mut session, opening("a", "Which road?"))).id;
    let act = code_for_second(&session, &id);
    session.hooks.commit = Some(Box::new(|stage| stage == CommitStage::BeforeCommit));
    assert!(matches!(
        submit(&mut session, stop(&id, "stop")),
        Err(Error::StopNotSaved)
    ));
    assert!(session.state.open[&id].frozen);
    let disk = session
        .store
        .as_ref()
        .unwrap()
        .replay(&id)
        .unwrap()
        .unwrap();
    assert_eq!(disk.talk.entries().count(), 4);
    assert!(disk.talk.result(MAIN).is_none());
    session.hooks.commit = None;
    assert!(matches!(submit(&mut session, act), Err(Error::Frozen)));
    assert!(matches!(
        submit(&mut session, stop(&id, "stop")),
        Ok(Answered::Act(Reply::Saved(_), _))
    ));
}

#[test]
fn words_are_private_atomic_and_restorable_and_failure_keeps_the_receipt() {
    let (_root, home) = home();
    let mut first = session(home.clone(), clock().0);
    let opened_talk = opened(submit(&mut first, opening("a", "Which road?")));
    let path = words_path(&home, &opened_talk.id);
    assert_eq!(opened_talk.seats[0].2.as_deref(), Some("oak"));
    let good = fs::read_to_string(&path).unwrap();
    let inode = File::open(&path).unwrap();
    assert_eq!(inode.metadata().unwrap().mode() & 0o7777, 0o600);
    fs::write(&path, "partial").unwrap();
    let repeat = opened(submit(&mut first, opening("a", "Which road?")));
    assert!(repeat.words_saved);
    assert_eq!(fs::read_to_string(&path).unwrap(), good);
    assert_ne!(
        fs::metadata(&path).unwrap().ino(),
        inode.metadata().unwrap().ino()
    );
    fs::remove_file(&path).unwrap();
    drop(first);
    let mut restart = session(home, clock().0);
    assert_eq!(fs::read_to_string(&path).unwrap(), good);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    let repeat = opened(submit(&mut restart, opening("a", "Which road?")));
    assert!(!repeat.words_saved);
    assert_eq!(repeat.id, opened_talk.id);
    assert_eq!(repeat.entry.get(), 1);
    assert_eq!(fs::metadata(path).unwrap().mode() & 0o7777, 0o640);
}

#[test]
fn a_saved_act_after_restart_does_not_use_offline_time() {
    let (_root, home) = home();
    let (first_clock, seconds) = clock();
    let mut first = session(home.clone(), first_clock);
    let id = opened(submit(&mut first, opening("a", "Which road?"))).id;
    seconds.store(7, Ordering::SeqCst);
    let request = say(&id, code(&first, &id, 1), "fact\nIt rained.");
    assert_eq!(act(submit(&mut first, request)), saved(5));
    drop(first);

    let (mut clock, seconds) = clock();
    seconds.store(100_000, Ordering::SeqCst);
    clock.wall = Box::new(|| UNIX_EPOCH + Duration::from_millis(100_000_007));
    let mut second = session(home, clock);
    let request = code_for_second(&second, &id);
    assert_eq!(act(submit(&mut second, request)), saved(6));
    assert_eq!(
        second.state.open[&id].saved.talk.time_used(MAIN).unwrap().0,
        Duration::from_secs(7)
    );
}

#[cfg(debug_assertions)]
#[tokio::test]
async fn a_step_limit_commits_without_a_request() {
    let (_root, home) = home();
    let mut first = session(home.clone(), clock().0);
    let id = opened(submit(&mut first, opening("a", "Which road?"))).id;
    drop(first);
    let (clock, seconds) = clock();
    let hooks = Hooks {
        commit: Some(Box::new(move |stage| {
            if stage == CommitStage::BeforeAnswer {
                seconds.store(1_000, Ordering::SeqCst);
            }
            false
        })),
    };
    let (writer, thread) = start(home.clone(), owner(), clock, ample, hooks).unwrap();
    let mut state = writer.subscribe();
    let answer = writer.try_submit(opening("a", "Which road?")).unwrap();
    assert_eq!(
        opened(
            tokio::time::timeout(Duration::from_secs(2), answer)
                .await
                .unwrap()
                .unwrap()
        )
        .entry
        .get(),
        1
    );
    tokio::time::timeout(
        Duration::from_secs(2),
        state.wait_for(|s| !s.open.contains_key(&id)),
    )
    .await
    .unwrap()
    .unwrap();
    let saved = Store::reader(&home, owner())
        .unwrap()
        .replay(&id)
        .unwrap()
        .unwrap();
    assert_eq!(
        saved.talk.result(MAIN).unwrap().outcome,
        Some(Outcome::TooFew)
    );
    writer.shutdown();
    thread.join().unwrap().unwrap();
}

#[test]
fn request_size_checks_each_limit() {
    let open = |families: usize| {
        let Request::Open(mut request) = opening("open", "Which road?") else {
            panic!()
        };
        request.seats = u16::try_from(families).unwrap();
        request.families = vec![("oak".into(), 1); families];
        Request::Open(request)
    };
    let say = |id_bytes: usize, head: usize, body_bytes: usize| {
        let id = TalkId::parse(&format!("t{}", "a".repeat(id_bytes - 1))).unwrap();
        target(
            &id,
            Call::Say {
                code: "code".into(),
                door: Door::Cli,
                answer: Answer::Cli {
                    head: vec!["fact".into(); head],
                    body: "a".repeat(body_bytes),
                },
            },
        )
    };
    let max_seats = usize::from(Format::builtin("decision").unwrap().seat_range().1);
    let mut missed = Vec::new();
    for (name, accepted, refused) in [
        ("families", open(max_seats), open(max_seats + 1)),
        ("head", say(5, 128, 0), say(5, 129, 0)),
        ("id", say(160, 0, 0), say(161, 0, 0)),
        ("bytes", say(5, 0, 1_049_276), say(5, 0, 1_049_277)),
    ] {
        assert!(accepted.size().is_ok(), "{name}");
        if refused.size() != Err(Error::Input) {
            missed.push(name);
        }
    }
    assert!(missed.is_empty(), "Limits not enforced: {missed:?}");
}

#[test]
fn a_full_list_of_families_fits_one_wire_request() {
    use crate::wire;

    let seats = Format::builtin("decision").unwrap().seat_range().1;
    let request = wire::Request {
        door: wire::Source::Terminal,
        call: wire::Command::Open {
            id: "a".repeat(64),
            format: "decision".into(),
            question: "Which road?".into(),
            options: vec!["One road".into(), "Another road".into()],
            seats,
            width: Some(50),
            groups: Some(3),
            ruling: false,
            stay: false,
            again: false,
            families: (1..=seats).map(|n| (format!("family{n:058}"), 1)).collect(),
        },
    };

    assert!(wire::encode(&request).is_ok());
}

#[test]
fn family_counts_must_fit_the_roster() {
    let (_root, home) = home();
    let mut writer = session(home, clock().0);
    for (count, valid) in [(4, false), (3, true)] {
        let Request::Open(mut request) = opening("a", "Which road?") else {
            panic!()
        };
        request.families = vec![("oak".into(), count)];
        let answer = submit(&mut writer, Request::Open(request));
        if valid {
            assert!(matches!(answer, Ok(Answered::Opened(_))));
        } else {
            assert!(matches!(answer, Err(Error::Input)));
        }
    }
}

#[test]
fn request_batches_end_at_each_hard_limit() {
    for (count, size, first) in [(1_025, 256, 1_024), (9, 512 * 1024, 8)] {
        let (send, receive) = mpsc::sync_channel(count);
        for _ in 0..count {
            send.send(Job {
                request: opening("a", "Which road?"),
                size,
                reply: None,
                priority: true,
            })
            .unwrap();
        }
        let mut batch = Vec::new();
        let mut carry = None;
        take_batch(
            &mut batch,
            &receive,
            &Weak::new(),
            &mut carry,
            Duration::ZERO,
        );
        assert_eq!(batch.len(), first);
        batch.clear();
        take_batch(
            &mut batch,
            &receive,
            &Weak::new(),
            &mut carry,
            Duration::ZERO,
        );
        assert_eq!(batch.len(), 1);
    }
}

fn fill_places(session: &mut Session, count: usize) {
    let jobs = (0..count)
        .map(|n| job(opening(&format!("place-{n}"), &format!("Path number {n}?"))))
        .collect::<Vec<_>>();
    let (answers, recovered, _) = session.process(&jobs).unwrap();
    assert!(!recovered);
    assert!(
        answers
            .into_iter()
            .all(|a| matches!(a, Ok(Answered::Opened(_))))
    );
}

#[cfg(debug_assertions)]
#[test]
fn recovery_checks_full_and_duplicate_refusals_against_saved_talks() {
    let (_root, home) = home();
    let mut session = session(home, clock().0);
    let existing = opened(submit(&mut session, opening("old", "Which road?"))).id;
    fill_places(&mut session, 198);
    let jobs = [
        job(opening("new", "Which route?")),
        job(opening("duplicate-new", " Which ROUTE !!")),
        job(opening("duplicate-old", "Which road?")),
        job(opening("over", "Which trail?")),
    ];
    session.hooks.commit = Some(Box::new(|stage| stage == CommitStage::BeforeCommit));
    let (answers, recovered, _) = session.process(&jobs).unwrap();
    assert!(recovered);
    assert!(
        matches!(answers.as_slice(), [Err(Error::NotSaved), Err(Error::NotSaved), Err(Error::Duplicate(id)), Err(Error::NotSaved)] if id == &existing)
    );
    assert_eq!(session.state.open.len(), 199);

    session.hooks.commit = Some(Box::new(|stage| stage == CommitStage::AfterCommit));
    let (answers, recovered, _) = session.process(&jobs).unwrap();
    assert!(recovered);
    assert!(
        matches!(answers.as_slice(), [Ok(Answered::Opened(new)), Err(Error::Duplicate(id)), Err(Error::Duplicate(old)), Err(Error::Full)] if id == &new.id && old == &existing)
    );
    assert_eq!(session.state.open.len(), 200);
}

#[test]
fn an_order_cannot_reopen_a_talk_when_all_places_are_in_use() {
    let (_root, home) = home();
    let (clock, seconds) = clock();
    let mut session = session(home, clock);
    let id = too_few(&mut session, &seconds);
    fill_places(&mut session, 200);
    let before = log_rows(&session.home);
    assert!(matches!(
        submit(&mut session, reopen(&id, "facts")),
        Err(Error::Full)
    ));
    assert_eq!(log_rows(&session.home), before);
    assert_eq!(session.state.open.len(), 200);
    assert!(
        session
            .store
            .as_ref()
            .unwrap()
            .replay(&id)
            .unwrap()
            .unwrap()
            .ended
    );
}

#[test]
fn the_writer_refuses_a_store_with_two_hundred_and_one_open_rows() {
    let (_root, home) = home();
    let (first_clock, seconds) = clock();
    let mut writer = session(home.clone(), first_clock);
    let id = too_few(&mut writer, &seconds);
    fill_places(&mut writer, 200);
    let store = writer.store.take().unwrap();
    assert_eq!(
        store
            .db
            .execute("UPDATE talk SET ended=0 WHERE id=?1", [id.as_str()])
            .unwrap(),
        1
    );
    assert!(matches!(
        Session::load(home, owner(), store, clock().0, ample, Hooks::default()),
        Err(store::Error::Damage)
    ));
}

#[test]
fn the_open_limit_and_question_duplicate_check_do_not_create_rows() {
    let (_root, home) = home();
    let mut session = session(home, clock().0);
    let id = opened(submit(&mut session, opening("a", "Which road?"))).id;
    assert!(
        matches!(submit(&mut session, opening("b", " Which    ROAD !!")), Err(Error::Duplicate(other)) if other == id)
    );
    let jobs = (1..200)
        .map(|n| job(opening(&format!("req-{n}"), &format!("Path number {n}?"))))
        .collect::<Vec<_>>();
    let (answers, _, _) = session.process(&jobs).unwrap();
    assert!(
        answers
            .into_iter()
            .all(|answer| matches!(answer, Ok(Answered::Opened(_))))
    );
    let Request::Open(mut open) = opening("last", "Path number 200?") else {
        panic!()
    };
    open.again = true;
    assert!(matches!(
        submit(&mut session, Request::Open(open)),
        Err(Error::Full)
    ));
    assert_eq!(session.state.open.len(), 200);
}

#[test]
fn text_cannot_include_a_word_from_an_ended_talk() {
    let (_root, home) = home();
    let (clock, seconds) = clock();
    let mut writer = session(home.clone(), clock);
    let id = too_few(&mut writer, &seconds);
    let loaded = writer.store.as_ref().unwrap().replay(&id).unwrap().unwrap();
    let seat_word = word(&id, Some(seat(1)), &loaded.key).to_ascii_uppercase();
    let lead_word = word(&id, None, &loaded.key);
    let other = opened(submit(&mut writer, opening("other", "Which route?"))).id;
    let before = log_rows(&home);
    let mut request = reopen(&id, "facts");
    let Request::Talk {
        call: Call::Order { text, .. },
        ..
    } = &mut request
    else {
        panic!()
    };
    *text = format!("Check the route ({seat_word}).");
    assert!(matches!(
        submit(&mut writer, request),
        Err(Error::Word(Field::Order))
    ));
    let request = say(
        &other,
        code(&writer, &other, 1),
        &format!("fact\nCheck {lead_word}."),
    );
    assert!(matches!(
        submit(&mut writer, request),
        Err(Error::Word(Field::Answer))
    ));
    assert_eq!(log_rows(&home), before);
}

#[test]
fn word_search_counts_only_distinct_candidates_not_in_memory() {
    let (_root, home) = home();
    let mut writer = session(home, clock().0);
    let live = opened(submit(&mut writer, opening("live", "Which route?"))).id;
    let mut text = String::new();
    for n in 0..32 {
        text.push_str(&format!("tlabel{n}-s1-0000000q "));
    }
    text.push_str(&"tlabel0-s1-0000000q ".repeat(40));
    let request = |text: &str| order(&live, "order", text);
    assert!(matches!(
        submit(&mut writer, request(&text)),
        Ok(Answered::Act(_, _))
    ));
    text.push_str("tlabel32-lead-0000000q");
    assert!(matches!(
        submit(&mut writer, request(&text)),
        Err(Error::Input)
    ));
}

#[test]
fn text_with_a_word_candidate_is_refused_if_the_key_cannot_be_read() {
    let (_root, home) = home();
    let (clock, seconds) = clock();
    let mut writer = session(home.clone(), clock);
    let id = too_few(&mut writer, &seconds);
    writer
        .store
        .as_ref()
        .unwrap()
        .db
        .execute("UPDATE talk SET key = X'00' WHERE id=?1", [id.as_str()])
        .unwrap();
    let other = opened(submit(&mut writer, opening("other", "Which route?"))).id;
    let before = log_rows(&home);
    let request = say(
        &other,
        code(&writer, &other, 1),
        &format!("fact\nLook at {}-s1-0000000q.", id.as_str()),
    );
    assert!(matches!(submit(&mut writer, request), Err(Error::Damaged)));
    assert_eq!(log_rows(&home), before);
}

#[test]
fn text_with_an_act_code_does_not_use_the_act() {
    let (_root, home) = home();
    let mut writer = session(home.clone(), clock().0);
    let id = opened(submit(&mut writer, opening("open", "Which route?"))).id;
    let code = code(&writer, &id, 1);
    let before = log_rows(&home);
    let response = submit(
        &mut writer,
        say(
            &id,
            code.clone(),
            &format!("fact\nCheck {}.", code.to_ascii_uppercase()),
        ),
    );
    let Err(error) = response else {
        panic!("The text must be refused.")
    };
    assert_eq!(error.exit(), 2);
    assert!(error.to_string().contains("answer contains an act code"));
    assert!(!error.to_string().contains(&code));
    assert_eq!(log_rows(&home), before);
    assert_eq!(
        act(submit(
            &mut writer,
            say(&id, code, "fact\nThe path is clear.")
        )),
        saved(5)
    );
}

#[test]
fn a_word_or_a_code_in_a_near_form_is_refused_first_and_not_repeated() {
    let (_root, home) = home();
    let mut session = session(home.clone(), clock().0);
    let talk = opened(submit(&mut session, opening("open", "Which route?")));
    let id = &talk.id;
    let own = code(&session, id, 1);
    let before = log_rows(&home);
    for (value, is_code) in [
        (&talk.seats[0].1, false),
        (&talk.seats[1].1, false),
        (&talk.lead, false),
        (&own, true),
    ] {
        for value in [value.clone(), value.to_ascii_uppercase()] {
            for near in [
                "Pass.\n{}",
                "**pass** {}",
                "fact {} is here.",
                "fact The road is {}",
                "fact The road is dry.\n---\n{}",
                "fact\nThe road is dry.\n---\nfact\n{}",
                "score A=8, B=3\n{}",
                "score A=8, B={}",
                "A: 8 B: 3\n{}",
                "A: {} B: 3",
                "A=8 B=3\n{}",
                "A=8 B=3 --because {}",
            ] {
                let source = near.replace("{}", &value);
                let (head, body) = source.split_once('\n').unwrap_or((&source, ""));
                let head: Vec<_> = head.split(' ').map(str::to_owned).collect();
                let field = if body.contains(&value) {
                    Field::Answer
                } else {
                    Field::AnswerHead
                };
                let cli = Call::Say {
                    code: own.clone(),
                    answer: Answer::Cli {
                        head,
                        body: body.to_owned(),
                    },
                    door: Door::Cli,
                };
                for (request, field) in [
                    (say(id, own.clone(), &source), Field::Answer),
                    (target(id, cli), field),
                ] {
                    let Err(error) = submit(&mut session, request) else {
                        panic!("{near} is not refused")
                    };
                    let expected = if is_code {
                        Error::ActCode(field)
                    } else {
                        Error::Word(field)
                    };
                    assert_eq!(error, expected, "{near}");
                    assert!(!error.to_string().contains(&value), "{near}");
                }
            }
        }
    }
    assert_eq!(log_rows(&home), before);
    // Without the value, the same form is saved.
    let reply = submit(&mut session, say(id, own, "fact The road is dry."));
    assert!(matches!(act(reply), Reply::Saved(_)));
}

#[test]
fn words_in_text_are_refused_before_other_checks_and_not_echoed() {
    let (_root, home) = home();
    let mut session = session(home, clock().0);
    let first = opened(submit(&mut session, opening("a", "Which road?")));
    let id = opened(submit(&mut session, opening("b", "Which path?"))).id;
    let access = first.seats[0].1.to_ascii_uppercase();
    let text = format!("Found {access}.");
    let Request::Open(mut option) = opening("c", "Which trail?") else {
        panic!()
    };
    option.options.push(text.clone());
    let Request::Open(mut family) = opening("d", "Which trail?") else {
        panic!()
    };
    family.families = vec![(first.lead.clone(), 1)];
    let Request::Open(mut format) = opening("f", "Which trail?") else {
        panic!()
    };
    format.format.clone_from(&text);
    for (request, field) in [
        (Request::Open(format), Field::Format),
        (opening("e", &text), Field::Question),
        (Request::Open(option), Field::Option(3)),
        (Request::Open(family), Field::Family),
        (say(&id, "bad code".into(), &text), Field::Answer),
        (order(&id, "order", &text), Field::Order),
        (
            target(
                &id,
                Call::Join {
                    seat: seat(2),
                    family: Some(first.lead.clone()),
                    door: Door::Cli,
                },
            ),
            Field::Family,
        ),
        (
            target(
                &id,
                Call::Stop {
                    id: rid("stop"),
                    actor: Control::Terminal,
                    reason: Some(text.clone()),
                },
            ),
            Field::Reason,
        ),
        (
            target(
                &id,
                Call::Rule {
                    id: rid("rule"),
                    actor: Control::Terminal,
                    run: 0,
                    choice: None,
                    reason: text.clone(),
                },
            ),
            Field::Reason,
        ),
        (
            target(
                &id,
                Call::Say {
                    code: "bad code".into(),
                    answer: Answer::Cli {
                        head: vec![text],
                        body: String::new(),
                    },
                    door: Door::Cli,
                },
            ),
            Field::AnswerHead,
        ),
    ] {
        let Err(error) = submit(&mut session, request) else {
            panic!("word allowed")
        };
        assert_eq!(error, Error::Word(field));
        assert!(!error.to_string().contains(&access));
        assert!(!error.to_string().contains(&first.lead));
    }
    assert_eq!(session.state.open[&id].saved.talk.entries().count(), 4);
}

#[test]
fn replays_a_ruled_play_with_all_view_and_act_rows() {
    let (_root, home) = home();
    let mut session = session(home.clone(), clock().0);
    let Request::Open(mut open) = opening("a", "Which road?") else {
        panic!()
    };
    open.ruling = true;
    let id = opened(submit(&mut session, Request::Open(open))).id;
    assert!(matches!(
        act(submit(
            &mut session,
            target(
                &id,
                Call::Join {
                    seat: seat(1),
                    family: Some("oak".into()),
                    door: Door::Relay
                }
            )
        )),
        Reply::Joined(_)
    ));
    let next = target(
        &id,
        Call::Show {
            seat: seat(1),
            door: Door::Cli,
            ask: Ask::Next {
                wait: false,
                relay: false,
            },
        },
    );
    let Answered::View(out) = submit(&mut session, next).unwrap() else {
        panic!()
    };
    assert!(out.page.is_some());
    let read = target(
        &id,
        Call::Show {
            seat: seat(1),
            door: Door::Cli,
            ask: Ask::Entry(EntryNo::new(1).unwrap()),
        },
    );
    let Answered::View(out) = submit(&mut session, read).unwrap() else {
        panic!()
    };
    assert!(out.text.contains("Which road?"));
    let order = order(&id, "order", "Check the old route.");
    assert!(matches!(
        act(submit(&mut session, order)),
        Reply::Ordered { .. }
    ));
    let reader = Store::reader(&home, owner()).unwrap();
    for (step, replies) in [
        (
            1,
            [
                "fact\nThe south road is dry.\n---\nThe west road is quiet.",
                "fact\nIce covers the north road.",
                "pass",
            ],
        ),
        (2, ["pass", "pass", "pass"]),
        (
            3,
            [
                "score A=8 B=3\nUse the dry road.",
                "score A=7 B=3\nAvoid the ice.",
                "score A=6 B=2\nUse the dry road.",
            ],
        ),
        (4, ["pass", "pass", "pass"]),
        (
            5,
            [
                "score A=8 B=3\nUse the dry road.",
                "score A=7 B=3\nAvoid the ice.",
                "score A=6 B=2\nUse the dry road.",
            ],
        ),
    ] {
        assert_eq!(
            session.state.open[&id]
                .saved
                .talk
                .current(MAIN)
                .unwrap()
                .0
                .step,
            step
        );
        for (idx, body) in replies.into_iter().enumerate() {
            let code = code(&session, &id, idx as u16 + 1);
            assert!(matches!(
                act(submit(&mut session, say(&id, code, body))),
                Reply::Saved(_)
            ));
        }
        let disk = reader.replay(&id).unwrap().unwrap();
        assert!(disk.talk == session.state.open[&id].saved.talk);
    }
    let call = || Call::Rule {
        id: rid("ruling"),
        actor: Control::Terminal,
        run: 0,
        choice: OptionId::parse("A"),
        reason: "Follow the votes.".into(),
    };
    let work = session
        .call(session.state.open[&id].clone(), &call())
        .unwrap();
    assert!(matches!(
        act(submit(&mut session, target(&id, call()))),
        Reply::Saved(_)
    ));
    let disk = reader.replay(&id).unwrap().unwrap();
    assert!(disk.ended);
    assert_eq!(
        disk.talk.result(MAIN).unwrap().outcome,
        Some(Outcome::Ruled)
    );
    assert!(disk.talk == work.active.saved.talk);
}

#[cfg(debug_assertions)]
fn check_reopen(mut writer: Session, id: TalkId, outcome: Outcome, from: &str, step: u16) {
    let home = writer.home.clone();
    let reader = Store::reader(&home, owner()).unwrap();
    let ended = reader.replay(&id).unwrap().unwrap();
    assert!(ended.ended);
    assert_eq!(ended.talk.result(MAIN).unwrap().outcome, Some(outcome));
    assert!(matches!(
        act(submit(&mut writer, reopen(&id, from))),
        Reply::Ordered { restart: Some(n), .. } if n == step
    ));
    reader
        .verify(Some(&id), |_, result| result.unwrap())
        .unwrap();
    drop(reader);
    drop(writer);

    let mut writer = session(home, clock().0);
    assert!(writer.state.open.contains_key(&id));
    let before = log_rows(&writer.home);
    writer.hooks.commit = Some(Box::new(|stage| stage == CommitStage::BeforeCommit));
    assert!(matches!(
        submit(&mut writer, next(&id, 1)),
        Err(Error::NotSaved)
    ));
    assert_eq!(log_rows(&writer.home), before);
    writer.hooks.commit = None;
    assert!(matches!(
        submit(&mut writer, next(&id, 1)),
        Ok(Answered::View(_))
    ));
    assert_eq!(log_rows(&writer.home), before + 1);
    let disk = writer.store.as_ref().unwrap().replay(&id).unwrap().unwrap();
    assert!(!disk.ended);
    assert!(matches!(
        disk.talk.entries().next_back().unwrap().row.action,
        Action::Shown(_)
    ));
}

#[cfg(debug_assertions)]
#[test]
fn an_order_reopens_a_talk_with_too_few_answers_on_disk() {
    let (_root, home) = home();
    let (clock, seconds) = clock();
    let mut writer = session(home, clock);
    let id = too_few(&mut writer, &seconds);
    check_reopen(writer, id, Outcome::TooFew, "facts", 1);
}

#[cfg(debug_assertions)]
#[test]
fn an_order_reopens_a_talk_without_a_ruling_on_disk() {
    let (_root, home) = home();
    let (clock, seconds) = clock();
    let mut writer = session(home, clock);
    let Request::Open(mut request) = opening("ruling", "Which road?") else {
        panic!("Expected an open request.");
    };
    request.ruling = true;
    let id = opened(submit(&mut writer, Request::Open(request))).id;
    for answer in [
        "fact\nThe road is dry.",
        "pass",
        "score A=8 B=3",
        "pass",
        "score A=8 B=3",
    ] {
        for n in 1..=3 {
            let request = say(&id, code(&writer, &id, n), answer);
            assert!(matches!(act(submit(&mut writer, request)), Reply::Saved(_)));
        }
    }
    seconds.store(72 * 3_600, Ordering::SeqCst);
    assert_eq!(
        act(submit(&mut writer, target(&id, Call::Limit))),
        Reply::Unchanged
    );
    check_reopen(writer, id, Outcome::NoRuling, "last_vote", 5);
}

#[cfg(debug_assertions)]
#[test]
fn recovery_leaves_other_talks_available_when_one_talk_does_not_replay() {
    let damage = "UPDATE entry SET at=18 WHERE talk=?1 AND n=3";
    recover_without(damage, Error::Damaged);
    recover_without(NEWER, Error::Newer);
}

/// The form in which a newer hall saves a talk.
const NEWER: &str = "UPDATE talk SET rules=3 WHERE id=?1";

#[cfg(debug_assertions)]
fn recover_without(sql: &str, reason: Error) {
    let (_root, home) = home();
    let mut writer = session(home, clock().0);
    let bad = opened(submit(&mut writer, opening("bad", "Which road?"))).id;
    let good = opened(submit(&mut writer, opening("good", "Which route?"))).id;
    let db = &writer.store.as_ref().unwrap().db;
    assert_eq!(db.execute(sql, [bad.as_str()]).unwrap(), 1);
    writer.hooks.commit = Some(Box::new(|stage| stage == CommitStage::BeforeCommit));
    let jobs = [
        job(next(&bad, 1)),
        job(stop(&bad, "bad-stop")),
        job(next(&good, 1)),
    ];
    let (answers, recovered, changed) = writer.process(&jobs).unwrap();
    assert!(recovered && changed);
    let errors: Vec<_> = answers.into_iter().map(Result::err).collect();
    let expected = [&reason, &reason, &Error::NotSaved];
    assert_eq!(errors, expected.map(|error| Some(error.clone())));
    assert_eq!(reason.exit(), 5);
    assert_eq!(writer.state.unreadable.get(&bad), Some(&reason));
    assert!(!writer.state.open.contains_key(&bad));
    writer.hooks.commit = None;
    assert_eq!(act(submit(&mut writer, stop(&good, "good-stop"))), saved(5));
    assert_eq!(submit(&mut writer, next(&bad, 1)).err(), Some(reason));
}

#[test]
fn a_newer_talk_takes_no_act_and_stops_no_other_talk() {
    let (_root, home) = home();
    let (clock_1, seconds) = clock();
    let mut first = session(home.clone(), clock_1);
    let newer = opened(submit(&mut first, opening("a", "Which bridge?"))).id;
    let good = opened(submit(&mut first, opening("b", "Which route?"))).id;
    let ended = too_few(&mut first, &seconds);
    let code = code(&first, &newer, 1);
    let db = &first.store.as_ref().unwrap().db;
    for id in [&newer, &ended] {
        assert_eq!(db.execute(NEWER, [id.as_str()]).unwrap(), 1);
    }
    drop(first);
    let rows = log_rows(&home);
    let mut restart = session(home.clone(), clock().0);
    for request in [
        opening("a", "Which bridge?"),
        next(&newer, 1),
        say(&newer, code, "fact\nThe south road is dry."),
        order(&newer, "order", "Use a dry road."),
        stop(&newer, "stop"),
        next(&ended, 1),
        reopen(&ended, "first_vote"),
    ] {
        assert_eq!(submit(&mut restart, request).err(), Some(Error::Newer));
    }
    assert_eq!(log_rows(&home), rows);
    assert_eq!(act(submit(&mut restart, stop(&good, "stop"))), saved(5));
}

#[test]
fn a_newer_talk_keeps_its_open_place() {
    let (_root, home) = home();
    let mut first = session(home.clone(), clock().0);
    let good = opened(submit(&mut first, opening("a", "Which road?"))).id;
    let db = &first.store.as_ref().unwrap().db;
    for n in 1..200 {
        db.execute("INSERT INTO talk SELECT ?1, format_sum, 3, key, ended, tail_n, tail_sum FROM talk WHERE id=?2", params![format!("t0{n:03}"), good.as_str()]).unwrap();
    }
    drop(first);
    let mut restart = session(home, clock().0);
    assert_eq!(restart.state.unreadable.len(), 199);
    let full = submit(&mut restart, opening("b", "Which trail?"));
    assert_eq!(full.err(), Some(Error::Full));
    assert_eq!(act(submit(&mut restart, stop(&good, "stop"))), saved(5));
    opened(submit(&mut restart, opening("b", "Which trail?")));
}

#[test]
fn a_damaged_talk_does_not_stop_the_writer_or_another_talk() {
    let (_root, home) = home();
    let mut first = session(home.clone(), clock().0);
    let bad = opened(submit(&mut first, opening("a", "Which road?"))).id;
    let good = opened(submit(&mut first, opening("b", "Which route?"))).id;
    first
        .store
        .as_ref()
        .unwrap()
        .db
        .execute(
            "UPDATE entry SET at=18 WHERE talk=?1 AND n=3",
            [bad.as_str()],
        )
        .unwrap();
    drop(first);
    let mut restart = session(home, clock().0);
    let Err(error) = submit(&mut restart, stop(&bad, "bad-stop")) else {
        panic!()
    };
    assert_eq!(error.exit(), 5);
    assert!(error.to_string().contains("hall verify"));
    assert_eq!(
        act(submit(&mut restart, stop(&good, "good-stop"))),
        saved(5)
    );
}

#[test]
fn an_invalid_id_does_not_stop_startup_and_takes_an_open_place() {
    let (_root, home) = home();
    let mut first = session(home.clone(), clock().0);
    let good = opened(submit(&mut first, opening("a", "Which road?"))).id;
    let db = &first.store.as_ref().unwrap().db;
    for n in 1..200 {
        db.execute("INSERT INTO talk SELECT ?1, format_sum, rules, key, ended, tail_n, tail_sum FROM talk WHERE id=?2", params![format!("bad {n}"), good.as_str()]).unwrap();
    }
    drop(first);
    let mut restart = session(home, clock().0);
    assert!(restart.state.open.contains_key(&good));
    assert!(matches!(
        submit(&mut restart, opening("b", "Which trail?")),
        Err(Error::Full)
    ));
    assert_eq!(act(submit(&mut restart, stop(&good, "stop"))), saved(5));
    assert!(matches!(
        submit(&mut restart, opening("b", "Which trail?")),
        Ok(Answered::Opened(_))
    ));
}

#[test]
fn open_makes_a_four_sign_id_and_eight_sign_words() {
    let (_root, home) = home();
    let mut session = session(home, clock().0);
    let opened_talk = opened(submit(&mut session, opening("a", "Which road?")));
    let alphabet = b"0123456789abcdefghjkmnpqrstvwxyz";
    let suffix = opened_talk.id.as_str().strip_prefix('t').unwrap();
    assert_eq!(suffix.len(), 4);
    assert!(suffix.bytes().all(|b| alphabet.contains(&b)));
    let (_, word_tag) = opened_talk.lead.rsplit_once('-').unwrap();
    assert_eq!(word_tag.len(), 8);
    let code = code(&session, &opened_talk.id, 1);
    assert_eq!(code.rsplit_once('-').unwrap().1.len(), 8);
}

#[test]
fn startup_removes_only_private_files_with_the_exact_words_stage_name() {
    let (_root, home) = home();
    let lost = home.join(".words-012abcdz");
    let similar = home.join(".words-012abcdz-copy");
    let bad = home.join(".words-012abcde");
    let link = home.join(".words-012abcdf");
    for file in [&lost, &similar, &bad] {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(file)
            .unwrap();
    }
    fs::set_permissions(&bad, fs::Permissions::from_mode(0o640)).unwrap();
    std::os::unix::fs::symlink(&similar, &link).unwrap();
    drop(session(home, clock().0));
    assert!(!lost.exists());
    assert!(similar.exists());
    assert!(bad.exists());
    assert!(link.is_symlink());
}

#[test]
fn ordinary_requests_leave_thirty_two_queue_places_for_controls() {
    let (send, _receive) = mpsc::sync_channel(4096);
    let (_, state) = watch::channel(Arc::new(Snapshot::default()));
    let writer = Writer {
        queue: Arc::new(Mutex::new(Some(Queue { send, ordinary: 0 }))),
        state,
    };
    for _ in 0..4064 {
        assert!(writer.try_submit(opening("a", "Which road?")).is_ok());
    }
    assert!(matches!(
        writer.try_submit(opening("b", "Which trail?")),
        Err(Error::Busy)
    ));
    let id = TalkId::parse("troad").unwrap();
    for _ in 0..16 {
        assert!(
            writer
                .try_submit(order(&id, "order", "Use the quiet room."))
                .is_ok()
        );
        assert!(writer.try_submit(stop(&id, "stop")).is_ok());
    }
    assert!(matches!(
        writer.try_submit(stop(&id, "stop")),
        Err(Error::Busy)
    ));
}

#[cfg(debug_assertions)]
#[tokio::test]
async fn no_receipt_or_snapshot_leaves_before_the_commit() {
    let (_root, home) = home();
    let (entered, boundary) = oneshot::channel();
    let mut entered = Some(entered);
    let (release, wait) = mpsc::sync_channel(1);
    let hooks = Hooks {
        commit: Some(Box::new(move |stage| {
            if stage == CommitStage::BeforeCommit
                && let Some(entered) = entered.take()
            {
                entered.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(2)).unwrap();
            }
            false
        })),
    };
    let (writer, thread) = start(home.clone(), owner(), clock().0, ample, hooks).unwrap();
    let mut receipt = writer.try_submit(opening("a", "Which road?")).unwrap();
    tokio::time::timeout(Duration::from_secs(2), boundary)
        .await
        .unwrap()
        .unwrap();
    let pending = matches!(receipt.try_recv(), Err(oneshot::error::TryRecvError::Empty));
    let hidden = writer.subscribe().borrow().open.is_empty();
    let reader = Store::reader(&home, owner()).unwrap();
    let absent = store::find_open(&reader.db, &rid("a")).unwrap().is_none();
    release.send(()).unwrap();
    assert!(pending, "a receipt left before commit");
    assert!(hidden, "a snapshot left before commit");
    assert!(
        absent,
        "a row was already committed at the before-commit boundary"
    );
    let opened_talk = opened(
        tokio::time::timeout(Duration::from_secs(2), receipt)
            .await
            .unwrap()
            .unwrap(),
    );
    assert!(
        writer
            .subscribe()
            .borrow()
            .open
            .contains_key(&opened_talk.id)
    );
    assert!(reader.replay(&opened_talk.id).unwrap().is_some());
    writer.shutdown();
    thread.join().unwrap().unwrap();
}

#[cfg(debug_assertions)]
#[tokio::test]
async fn an_unsaved_limit_waits_before_its_next_try_without_blocking_another_talk() {
    let (_root, home) = home();
    let mut first = session(home.clone(), clock().0);
    let bad = opened(submit(&mut first, opening("a", "Which road?"))).id;
    let good = opened(submit(&mut first, opening("b", "Which route?"))).id;
    drop(first);
    let (clock, seconds) = clock();
    let file = home.join("hall.db");
    let damaged = bad.clone();
    let (commits, tries) = mpsc::sync_channel(8);
    let mut armed = false;
    let hooks = Hooks {
        commit: Some(Box::new(move |stage| {
            if stage == CommitStage::BeforeAnswer && !armed {
                let db = Connection::open(&file).unwrap();
                db.execute("UPDATE talk SET tail_n=0 WHERE id=?1", [damaged.as_str()])
                    .unwrap();
                seconds.store(1_000, Ordering::SeqCst);
                armed = true;
            } else if stage == CommitStage::BeforeCommit && armed {
                assert!(!matches!(
                    commits.try_send(()),
                    Err(mpsc::TrySendError::Disconnected(_))
                ));
            }
            false
        })),
    };
    let (writer, thread) = start(home, owner(), clock, ample, hooks).unwrap();
    let mut state = writer.subscribe();
    let receipt = writer.try_submit(opening("a", "Which road?")).unwrap();
    let _opened = opened(
        tokio::time::timeout(Duration::from_secs(2), receipt)
            .await
            .unwrap()
            .unwrap(),
    );
    tokio::time::timeout(
        Duration::from_secs(2),
        state.wait_for(|s| !s.open.contains_key(&good)),
    )
    .await
    .unwrap()
    .unwrap();
    tries.recv_timeout(Duration::from_secs(2)).unwrap();
    let extra = tries.recv_timeout(Duration::from_millis(50));
    let receipt = writer.try_submit(opening("c", "Which trail?")).unwrap();
    let _other = opened(
        tokio::time::timeout(Duration::from_secs(2), receipt)
            .await
            .unwrap()
            .unwrap(),
    );
    writer.shutdown();
    thread.join().unwrap().unwrap();
    assert!(
        matches!(extra, Err(mpsc::RecvTimeoutError::Timeout)),
        "the due talk tried again in the same fake instant"
    );
}

fn owner() -> u32 {
    rustix::process::geteuid().as_raw()
}

#[test]
fn a_words_file_of_the_wrong_expected_owner_is_not_replaced() {
    let (_root, home) = home();
    let mut session = session(home.clone(), clock().0);
    let opened_talk = opened(submit(&mut session, opening("a", "Which road?")));
    let path = words_path(&home, &opened_talk.id);
    fs::write(&path, "original").unwrap();
    let saved = &session.state.open[&opened_talk.id].saved;
    let error = write_words(&home, owner() ^ 1, saved).unwrap_err();
    assert!(
        matches!(error, store::Error::Private(host::Error::NotPrivate { path: rejected, .. }) if rejected == path)
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "original");
}

#[cfg(debug_assertions)]
#[test]
fn a_silent_act_and_the_close_after_it_survive_a_commit_error() {
    for stage in [CommitStage::BeforeCommit, CommitStage::AfterCommit] {
        let (_root, home) = home();
        let mut session = session(home.clone(), clock().0);
        let id = opened(submit(&mut session, opening("a", "Which road?"))).id;
        for n in [1, 2] {
            let code = code(&session, &id, n);
            act(submit(&mut session, say(&id, code, "fact\nIt rained.")));
        }
        let (place, _) = session.state.open[&id].saved.talk.current(MAIN).unwrap();
        let silent = || {
            target(
                &id,
                Call::Silent {
                    seat: seat(3),
                    actor: Control::Lead(Door::Relay),
                    at: Some((place, 0)),
                },
            )
        };
        let count = log_rows(&home);
        session.hooks.commit = Some(Box::new(move |now| now == stage));
        let first = submit(&mut session, silent());
        replay_matches(&session);
        session.hooks.commit = None;
        if stage == CommitStage::BeforeCommit {
            assert!(matches!(first, Err(Error::NotSaved)));
            assert_eq!(log_rows(&home), count);
        } else {
            assert_eq!(act(first), saved(7));
        }
        // The act, the close and the start of the next step are three rows, also after a repeat.
        for _ in 0..2 {
            assert_eq!(act(submit(&mut session, silent())), saved(7));
            assert_eq!(log_rows(&home), count + 3);
        }
        replay_matches(&session);
        let talk = &session.state.open[&id].saved.talk;
        assert_eq!(talk.current(MAIN).unwrap().0.step, 2);
        let row = talk.entry(EntryNo::new(7).unwrap()).unwrap();
        assert!(row.author() == hall_core::entry::Author::Lead && row.row.door == Door::Relay);
    }
}

/// A talk of many seats, with each row that it saves.
struct Large {
    talk: Talk,
    rows: Vec<engine::Planned>,
}

const LARGE_KEY: [u8; 32] = [7; 32];

impl Large {
    fn open(seats: u16, groups: u16) -> Self {
        let format = Format::builtin("decision").unwrap();
        let mut large = Self {
            talk: Talk::new(TalkId::parse("tbig").unwrap(), format),
            rows: Vec::new(),
        };
        let reply = large.send(Input::Open(Open {
            id: rid("large"),
            question: "Which road?",
            options: &["One road", "Another road"],
            seats,
            width: 5,
            groups,
            ruling: false,
            stay: false,
            again: false,
            door: Door::Cli,
        }));
        assert!(matches!(reply, Reply::Saved(_)));
        large
    }

    fn send(&mut self, input: Input<'_>) -> Reply {
        let env = Env {
            at: 7,
            seed: &[3; 32],
            key: &LARGE_KEY,
            since_last: Duration::ZERO,
        };
        let decision = engine::decide(&self.talk, input, &env).unwrap();
        for row in &decision.drafts {
            row.apply(&mut self.talk).unwrap();
        }
        self.rows.extend(decision.drafts);
        decision.reply
    }

    fn say(&mut self, seat: SeatId, answer: &str) {
        let card = self.talk.card(MAIN, seat, &LARGE_KEY, false).unwrap();
        let say = Say {
            code: &card.code.unwrap(),
            answer: AnswerInput::Relay(answer),
            door: Door::Relay,
        };
        assert!(matches!(self.send(Input::Say(say)), Reply::Saved(_)));
    }

    /// Give each seat this many rows with pages.
    fn fill_seats(&mut self, most: usize) {
        let mut used = BTreeMap::<SeatId, usize>::new();
        for row in &self.rows {
            if let Action::Say { key, .. } = &row.draft.row.action {
                *used.entry(key.seat).or_default() += 1;
            }
        }
        for seat in self.talk.roster().unwrap().seats.clone() {
            for n in used.get(&seat).copied().unwrap_or_default()..most {
                let shown = Shown {
                    page: u16::try_from(1_000 + n).unwrap(),
                    ids: Vec::new(),
                    act_card: true,
                    version: 2,
                };
                let row = engine::Planned {
                    n: EntryNo::new(self.rows.len() as u64 + 1).unwrap(),
                    draft: Draft {
                        row: Row {
                            talk: self.talk.id().clone(),
                            place: self.talk.current(MAIN).unwrap().0,
                            ord: self.talk.newest_order(),
                            at: 7,
                            used: Duration::ZERO,
                            door: Door::Cli,
                            action: Action::Shown(seat),
                            data: Data {
                                rules: self.talk.rules(),
                                value: Payload::Shown(shown),
                            },
                        },
                        body: None,
                    },
                };
                row.apply(&mut self.talk).unwrap();
                self.rows.push(row);
            }
        }
    }

    /// Each due seat gives an act with the most parts.
    fn act(&mut self) {
        for seat in self.talk.due(MAIN).unwrap().seats {
            self.say(seat, &self.answers(seat));
        }
    }

    fn answers(&self, seat: SeatId) -> String {
        let (place, plan) = self.talk.current(MAIN).unwrap();
        let scores: String = plan
            .options
            .iter()
            .map(|o| format!(" {}=5", o.label))
            .collect();
        let texts: Vec<_> = match (place.step, place.lap) {
            (1, _) => (1..=3)
                .map(|n| format!("fact\nMap {n} of {seat} shows a gate."))
                .collect(),
            (2, _) => vec![format!("option\nUse gate {seat}.")],
            (3 | 5, _) => vec![format!("score{scores}\nIt is level.")],
            (4, 1) => ["A", "B"]
                .map(|to| format!("objection --to {to}\nMap {seat} is old."))
                .into(),
            _ => plan
                .debts
                .iter()
                .filter(|debt| debt.seat == seat)
                .map(|debt| format!("answer --to {}\nThe map is new.", debt.objection))
                .collect(),
        };
        texts.join("\n---\n")
    }
}

#[test]
fn the_largest_rows_of_a_talk_are_not_longer_than_open_expects() {
    let mut sizes = Vec::new();
    for (seats, groups) in [(12, 1), (500, 1), (500, 3)] {
        let mut large = Large::open(seats, groups);
        // The number of each entry then has up to five digits, as in a full talk.
        large.fill_seats(100.min(10_000 / usize::from(seats)));
        while large.talk.result(MAIN).is_none() {
            large.act();
        }
        let last = large.talk.result(MAIN).unwrap();
        assert_eq!(
            last.last.as_ref().unwrap().counted.len(),
            usize::from(seats)
        );
        let longest = |is_kind: fn(&Payload) -> bool| {
            let rows = large.rows.iter().map(|row| &row.draft.row.data);
            let kind = rows.filter(|data| is_kind(&data.value));
            kind.map(|data| serde_json::to_vec(data).unwrap().len())
                .max()
                .unwrap()
        };
        let start = longest(|value| matches!(value, Payload::Start(_)));
        let close = longest(|value| matches!(value, Payload::Close(_)));
        let result = longest(|value| matches!(value, Payload::Result(_)));
        let numbers = Numbers {
            seats,
            width: 5,
            options: 2,
            distinct: 2,
            ruling: false,
            groups,
        };
        let most = row_bytes(large.talk.format(), &numbers).unwrap();
        assert!(
            start.max(close).max(result) <= most,
            "{start}, {close}, {result} and {most}"
        );
        assert!(most < 1024 * 1024);
        // The formula is no wild guess for a large talk.
        assert!(seats < 500 || most <= 3 * start, "{start} and {most}");
        sizes.push((start, most));
    }
    // Each group brings lists of its own.
    let [_, (one, one_most), (three, three_most)] = sizes.try_into().unwrap();
    assert!(three - one > 10_000 && three_most - one_most >= three - one);
}

impl Large {
    /// Save the talk in a new store, and start a writer for it.
    fn session(&self, home: PathBuf, clock: Clock) -> Session {
        let mut store = Store::open(&home, owner()).unwrap();
        let empty = Talk::new(self.talk.id().clone(), self.talk.format().clone());
        let tx = store.db.transaction().unwrap();
        let mut sum = store::insert_talk(&tx, &empty, &LARGE_KEY).unwrap();
        for row in &self.rows {
            sum = store::append(&tx, row, &sum).unwrap();
        }
        tx.commit().unwrap();
        drop(store);
        session(home, clock)
    }
}

#[test]
fn full_seats_block_no_close_no_order_and_no_stop_in_the_store() {
    let mut large = Large::open(500, 3);
    // The facts and the options are complete, and the first vote waits for each seat.
    large.act();
    large.act();
    large.fill_seats(100);
    let vote = large.answers(seat(1));
    let id = large.talk.id().clone();
    let (_root, home) = home();
    let (clock, seconds) = clock();
    let mut session = large.session(home, clock);
    let vote = say(&id, code(&session, &id, 1), &vote);
    assert_eq!(act(submit(&mut session, vote)), Refusal::Full.into());

    // The time of the vote ends, and an order starts it again.
    seconds.store(1_000_000, Ordering::SeqCst);
    let close = submit(&mut session, target(&id, Call::Limit));
    assert_eq!(act(close), Reply::Unchanged);
    assert!(!session.state.open.contains_key(&id));
    let again = submit(&mut session, order(&id, "again", "Look at the last map."));
    let Reply::Ordered { restart, .. } = act(again) else {
        panic!("The order was not saved");
    };
    assert_eq!(restart, Some(3));
    // The talk has no page 99, so this refusal shows that the hall made no card.
    for page in [1, 99] {
        let call = Call::Show {
            seat: seat(1),
            door: Door::Cli,
            ask: Ask::Page { page, wait: false },
        };
        let reply = act(submit(&mut session, target(&id, call)));
        assert_eq!(reply, Refusal::Full.into());
    }
    let end = submit(&mut session, stop(&id, "stop"));
    assert!(matches!(act(end), Reply::Saved(_)));

    let store = session.store.as_ref().unwrap();
    let saved = store.replay(&id).unwrap().unwrap();
    assert!(saved.ended);
    let result = saved.talk.result(MAIN).unwrap();
    assert_eq!(result.outcome, Some(Outcome::Stopped));
}
