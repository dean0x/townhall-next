use super::*;
use std::fs::{self, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, symlink};

use rusqlite::Connection;

pub(crate) fn home() -> (tempfile::TempDir, std::path::PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("home");
    fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
    (root, path)
}

#[test]
fn makes_a_private_store() {
    let (_root, home) = home();
    let _store = Store::open(&home, owner()).unwrap();
    let files = fs::read_dir(home)
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(files.len(), 3);
    for file in files {
        assert_eq!(
            file.metadata().unwrap().permissions().mode() & 0o7777,
            0o600
        );
    }
}

fn private_file(path: &Path) {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
}

#[test]
fn rejects_unknown_or_new_schema_without_changes() {
    for sql in ["CREATE TABLE other (n INTEGER)", "PRAGMA user_version=2"] {
        let (_root, home) = home();
        let file = home.join("hall.db");
        private_file(&file);
        Connection::open(&file).unwrap().execute_batch(sql).unwrap();
        let before = fs::read(&file).unwrap();
        assert!(Store::open(&home, owner()).is_err());
        assert_eq!(fs::read(&file).unwrap(), before);
        assert_eq!(fs::read_dir(home).unwrap().count(), 1);
    }
}

fn assert_private_refusal(home: &Path, name: &str) {
    let expected = home.canonicalize().unwrap().join(name);
    assert!(
        matches!(Store::open(home, owner()), Err(Error::Private(host::Error::NotPrivate { path, .. })) if path == expected),
        "accepted {name}"
    );
}

#[test]
fn rejects_a_symbolic_link_before_a_write() {
    let (_root, home) = home();
    let target = home.join("target");
    private_file(&target);
    symlink(&target, home.join(NAME)).unwrap();
    assert_private_refusal(&home, NAME);
    assert_eq!(fs::metadata(&target).unwrap().len(), 0);
}

#[test]
fn rejects_a_hard_link_before_a_write() {
    let (_root, home) = home();
    let target = home.join("target");
    private_file(&target);
    fs::hard_link(&target, home.join(NAME)).unwrap();
    assert_private_refusal(&home, NAME);
    assert_eq!(fs::metadata(&target).unwrap().len(), 0);
}

#[test]
fn rejects_wrong_modes_before_a_write() {
    let (_root, home) = home();
    let path = home.join(NAME);
    private_file(&path);
    for name in [NAME, "hall.db-journal", "hall.db-wal", "hall.db-shm"] {
        let check = home.join(name);
        if name != NAME {
            private_file(&check);
        }
        fs::set_permissions(&check, fs::Permissions::from_mode(0o640)).unwrap();
        assert_private_refusal(&home, name);
        assert_eq!(fs::metadata(&path).unwrap().len(), 0);
        if name == NAME {
            fs::set_permissions(&check, fs::Permissions::from_mode(0o600)).unwrap();
        } else {
            fs::remove_file(check).unwrap();
        }
    }
}

use hall_core::engine::{self, Env, Input, Open};

fn sample(db: &mut Connection, label: &str, request: &str) -> TalkId {
    let id = TalkId::parse(label).unwrap();
    let talk = Talk::new(id.clone(), Format::builtin("decision").unwrap());
    let key = [22; 32];
    let tx = db.transaction().unwrap();
    let mut sum = insert_talk(&tx, &talk, &key).unwrap();
    let decision = engine::decide(
        &talk,
        Input::Open(Open {
            id: RequestId::new(request.into()).unwrap(),
            question: "Which road?",
            options: &["A wide road", "A narrow road"],
            seats: 3,
            width: 3,
            ruling: false,
            stay: false,
            again: true,
            door: Door::Cli,
        }),
        &Env {
            at: 123_456,
            since_last: Duration::ZERO,
            key: &key,
            seed: &[42; 32],
        },
    )
    .unwrap();
    for row in &decision.drafts {
        sum = append(&tx, row, &sum).unwrap();
    }
    tx.commit().unwrap();
    id
}

#[test]
fn verify_finds_changed_lost_or_moved_rows_without_touching_other_talks() {
    for sql in [
        "UPDATE entry SET at = at + 1 WHERE talk=?1 AND n=4",
        "UPDATE entry SET door = 'relay' WHERE talk=?1 AND n=1",
        "UPDATE body SET text = 'Changed.' WHERE talk=?1 AND n=2",
        "DELETE FROM entry WHERE talk=?1 AND n=3",
        "DELETE FROM entry WHERE talk=?1 AND n=4",
        "UPDATE entry SET n=n+100 WHERE talk=?1 AND n IN(3,4); UPDATE entry SET n=107-n WHERE talk=?1 AND n>=100;",
    ] {
        let (_root, home) = home();
        let mut store = Store::open(&home, owner()).unwrap();
        let bad = sample(&mut store.db, "tbad", "call1");
        let good = sample(&mut store.db, "tgood", "call2");
        store.verify(None, |_, result| result.unwrap()).unwrap();
        store.db.pragma_update(None, "foreign_keys", false).unwrap();
        for statement in sql.split(';').filter(|s| !s.trim().is_empty()) {
            store.db.execute(statement, [bad.as_str()]).unwrap();
        }
        let reader = Store::reader(&home, owner()).unwrap();
        let mut checked = Vec::new();
        reader
            .verify(None, |id, result| {
                checked.push((id.to_owned(), result.is_ok()))
            })
            .unwrap();
        assert_eq!(
            checked,
            [
                (bad.as_str().to_owned(), false),
                (good.as_str().to_owned(), true)
            ],
            "{sql}"
        );
        assert!(reader.replay(&bad).is_err());
        assert_eq!(
            reader
                .replay(&good)
                .unwrap()
                .unwrap()
                .talk
                .entries()
                .count(),
            4
        );
    }
}

#[test]
fn verify_refuses_a_changed_counted_ballot() {
    use hall_core::engine::{Reply, Say};
    use hall_core::text::AnswerInput;
    let (_root, home) = home();
    let mut store = Store::open(&home, owner()).unwrap();
    let bad = sample(&mut store.db, "tbad", "call1");
    let good = sample(&mut store.db, "tgood", "call2");
    let Loaded { mut talk, key, .. } = store.replay(&bad).unwrap().unwrap();
    let tx = store.db.transaction().unwrap();
    let mut sum = follow(&tx, &bad).unwrap();
    for answer in [
        "fact\nThe road is clear.",
        "pass",
        "score A=7 B=3",
        "pass",
        "score A=8 B=2",
    ] {
        for n in 1..=3 {
            let code = talk
                .card(MAIN, SeatId::new(n).unwrap(), &key, false)
                .unwrap()
                .code
                .unwrap();
            let decision = engine::decide(
                &talk,
                Input::Say(Say {
                    code: &code,
                    answer: AnswerInput::Relay(answer),
                    door: Door::Relay,
                }),
                &Env {
                    at: 123_456,
                    since_last: Duration::ZERO,
                    key: &key,
                    seed: &[42; 32],
                },
            )
            .unwrap();
            assert!(matches!(decision.reply, Reply::Saved(_)));
            for row in decision.drafts {
                sum = append(&tx, &row, &sum).unwrap();
                row.apply(&mut talk).unwrap();
            }
        }
    }
    tx.commit().unwrap();
    store.verify(None, |_, result| result.unwrap()).unwrap();
    let (n, bytes): (i64, Vec<u8>) = store
        .db
        .query_row(
            "SELECT n, data FROM entry WHERE talk=?1 AND kind='result' ORDER BY n DESC LIMIT 1",
            [bad.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let mut payload: Data<Payload> = serde_json::from_slice(&bytes).unwrap();
    let Payload::Result(result) = &mut payload.value else {
        panic!("No result row.")
    };
    let last = result.last.as_mut().unwrap();
    assert_ne!(last.counted[0].get(), 1);
    last.counted[0] = EntryNo::new(1).unwrap();
    let changed = serde_json::to_vec(&payload).unwrap();
    assert_eq!(
        store
            .db
            .execute(
                "UPDATE entry SET data=?3 WHERE talk=?1 AND n=?2",
                params![bad.as_str(), n, changed]
            )
            .unwrap(),
        1
    );
    assert!(store.replay(&bad).is_err());
    assert!(store.replay(&good).unwrap().is_some());
}

#[test]
fn sqlite_refuses_each_duplicate_key_even_with_a_different_row_number() {
    let (_root, home) = home();
    let mut store = Store::open(&home, owner()).unwrap();
    let a = sample(&mut store.db, "ta", "one");
    let b = sample(&mut store.db, "tb", "two");
    let db = &store.db;
    db.execute(
        "UPDATE entry SET act='close', kind='' WHERE talk=?1 AND n=2",
        [a.as_str()],
    )
    .unwrap();
    db.execute(
        "UPDATE entry SET act='say', seat=1, kind='fact' WHERE talk=?1 AND n=3",
        [a.as_str()],
    )
    .unwrap();
    db.execute(
        "UPDATE entry SET act='order', kind='', rid='three' WHERE talk=?1 AND n=4",
        [a.as_str()],
    )
    .unwrap();
    let duplicate = "INSERT INTO entry SELECT ?1, 5, run,ord,step,lap,panel,grp,seat,slot,rev,part,act,kind,late,at,used,door,rid,hash,sum,data FROM entry WHERE talk=?2 AND n=?3";
    for (target, n) in [(&b, 1), (&a, 2), (&a, 3), (&a, 4)] {
        let error = db
            .execute(duplicate, params![target.as_str(), a.as_str(), n])
            .unwrap_err();
        assert_eq!(
            error.sqlite_error_code(),
            Some(rusqlite::ErrorCode::ConstraintViolation)
        );
    }
    assert!(
        db.execute(duplicate, params![b.as_str(), a.as_str(), 4])
            .is_ok()
    );
}

#[test]
fn inspects_a_newer_version_in_the_wal_without_creating_a_side_file() {
    let (_src, source) = home();
    let path = source.join(NAME);
    private_file(&path);
    let db = Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; PRAGMA user_version=9")
        .unwrap();
    let (_dst, copy) = home();
    for name in [NAME, "hall.db-wal"] {
        let dest = copy.join(name);
        fs::copy(source.join(name), &dest).unwrap();
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert!(matches!(Store::open(&copy, owner()), Err(Error::Newer)));
    for name in [NAME, "hall.db-wal"] {
        assert_eq!(
            fs::read(copy.join(name)).unwrap(),
            fs::read(source.join(name)).unwrap()
        );
    }
    assert!(!copy.join("hall.db-shm").exists());
}

#[test]
fn verify_reports_a_malformed_id_and_finishes_the_other_talks() {
    let (_root, home) = home();
    let mut store = Store::open(&home, owner()).unwrap();
    let _good = sample(&mut store.db, "tgood", "call1");
    store
        .db
        .execute(
            "INSERT INTO talk SELECT ?1, format_sum, rules, key, ended, tail_n, tail_sum FROM talk",
            ["bad\u{1b}id"],
        )
        .unwrap();
    let mut checked = Vec::new();
    store
        .verify(None, |id, result| {
            checked.push((id.to_owned(), result.is_ok()))
        })
        .unwrap();
    assert_eq!(
        checked,
        [("bad\\u{1b}id".into(), false), ("tgood".into(), true)]
    );
}

fn owner() -> u32 {
    rustix::process::geteuid().as_raw()
}

#[test]
fn a_file_of_the_wrong_expected_owner_is_refused_before_any_write() {
    let (_root, home) = home();
    let db = home.join(NAME);
    for path in [
        db.clone(),
        side(&db, "-journal"),
        side(&db, "-wal"),
        side(&db, "-shm"),
    ] {
        private_file(&path);
        let error = file_state(&db, owner() ^ 1).unwrap_err();
        assert!(
            matches!(error, Error::Private(host::Error::NotPrivate { path: rejected, .. }) if rejected == path)
        );
        assert_eq!(fs::metadata(&path).unwrap().len(), 0);
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn a_later_shown_row_keeps_a_talk_ended() {
    let (_root, home) = home();
    let mut store = Store::open(&home, owner()).unwrap();
    let id = sample(&mut store.db, "tended", "open");
    let mut saved = store.replay(&id).unwrap().unwrap();
    let env = Env {
        at: 123_457,
        since_last: Duration::ZERO,
        key: &saved.key,
        seed: &[42; 32],
    };
    let stop = engine::decide(
        &saved.talk,
        Input::Stop(engine::Stop {
            id: RequestId::new("stop".into()).unwrap(),
            track: MAIN,
            actor: engine::Control::Terminal,
            reason: None,
        }),
        &env,
    )
    .unwrap();
    let mut sum = follow(&store.db, &id).unwrap();
    for row in &stop.drafts {
        sum = append(&store.db, row, &sum).unwrap();
        row.apply(&mut saved.talk).unwrap();
    }
    assert!(store.replay(&id).unwrap().unwrap().ended);
    let (place, _) = saved.talk.current(MAIN).unwrap();
    let show = engine::decide(
        &saved.talk,
        Input::Shown {
            place,
            order: 0,
            seat: SeatId::new(1).unwrap(),
            shown: talk::Shown {
                page: 1,
                ids: Vec::new(),
                act_card: false,
                version: RULES,
            },
            door: Door::Cli,
        },
        &env,
    )
    .unwrap();
    assert_eq!(show.drafts.len(), 1);
    append(&store.db, &show.drafts[0], &sum).unwrap();
    assert!(store.replay(&id).unwrap().unwrap().ended);
}
