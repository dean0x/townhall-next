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
    let store = Store::open(&home, owner()).unwrap();
    assert_writer_settings(&store.db);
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

fn assert_writer_settings(db: &Connection) {
    for (name, wanted) in [
        ("synchronous", 2i64),
        ("fullfsync", 1),
        ("secure_delete", 1),
        ("foreign_keys", 1),
    ] {
        assert_eq!(
            db.pragma_query_value(None, name, |r| r.get::<_, i64>(0))
                .unwrap(),
            wanted,
            "{name}"
        );
    }
}

#[test]
fn the_writer_sets_each_value_from_a_contrary_value() {
    let (_root, home) = home();
    let file = home.join("sample.db");
    private_file(&file);
    let db = Connection::open(&file).unwrap();
    let mut missed = Vec::new();
    for name in ["synchronous", "fullfsync", "secure_delete", "foreign_keys"] {
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA fullfsync=ON; PRAGMA secure_delete=ON; PRAGMA foreign_keys=ON").unwrap();
        db.pragma_update(None, name, "OFF").unwrap();
        if configure_writer(&db).is_err() {
            missed.push(name);
        } else {
            assert_writer_settings(&db);
        }
    }
    assert!(missed.is_empty(), "Settings not applied: {missed:?}");
}

#[test]
fn a_stage_does_not_replace_an_existing_store() {
    let (_root, home) = home();
    let path = home.join(NAME);
    let stage = home.join(STAGE);
    private_file(&path);
    private_file(&stage);
    fs::write(&path, b"Existing store").unwrap();
    fs::write(&stage, b"New store").unwrap();
    assert!(
        matches!(install(&stage, &path), Err(Error::Io(e)) if e.kind() == io::ErrorKind::AlreadyExists)
    );
    assert_eq!(fs::read(&path).unwrap(), b"Existing store");
    assert_eq!(fs::read(&stage).unwrap(), b"New store");
}

#[test]
fn a_leftover_stage_does_not_block_creation() {
    let (_root, home) = home();
    let stage = home.join(".hall.db.stage");
    let journal = side(&stage, "-journal");
    for path in [&stage, &journal] {
        private_file(path);
        fs::write(path, b"Incomplete file").unwrap();
    }
    let mut store = Store::open(&home, owner()).unwrap();
    assert!(!stage.exists());
    assert!(!journal.exists());
    let good = sample(&mut store.db, "tgood", "open");
    drop(store);
    assert!(
        Store::reader(&home, owner())
            .unwrap()
            .replay(&good)
            .unwrap()
            .is_some()
    );
}

#[test]
fn a_foreign_stage_object_is_not_changed() {
    let (_root, home) = home();
    let stage = home.join(".hall.db.stage");
    let journal = side(&stage, "-journal");
    private_file(&stage);
    fs::write(&stage, b"Incomplete file").unwrap();
    let target = home.join("target");
    private_file(&target);
    symlink(&target, &journal).unwrap();
    assert_private_refusal(&home, ".hall.db.stage-journal");
    assert!(!home.join(NAME).exists());
    assert_eq!(fs::read(stage).unwrap(), b"Incomplete file");
    assert_eq!(fs::read_link(journal).unwrap(), target);
}

#[test]
fn an_orphaned_wal_does_not_create_a_store() {
    let (_root, home) = home();
    let path = home.join(NAME);
    let extra = side(&path, "-wal");
    private_file(&extra);
    fs::write(&extra, b"Other file").unwrap();
    assert!(matches!(Store::open(&home, owner()), Err(Error::Schema)));
    assert!(!path.exists());
    assert_eq!(fs::read(extra).unwrap(), b"Other file");
}

#[test]
fn a_foreign_journal_does_not_change_the_store() {
    let (_root, home) = home();
    drop(Store::open(&home, owner()).unwrap());
    let path = home.join(NAME);
    let journal = side(&path, "-journal");
    private_file(&journal);
    fs::write(&journal, b"Other file").unwrap();
    let before = fs::read(&path).unwrap();
    assert!(matches!(Store::open(&home, owner()), Err(Error::Schema)));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read(journal).unwrap(), b"Other file");
}

#[test]
fn a_different_version_one_schema_is_not_changed() {
    let (_root, home) = home();
    drop(Store::open(&home, owner()).unwrap());
    let file = home.join(NAME);
    let db = Connection::open(&file).unwrap();
    db.execute_batch("DROP INDEX one_act").unwrap();
    drop(db);
    let before = fs::read(&file).unwrap();
    assert!(matches!(Store::open(&home, owner()), Err(Error::Schema)));
    assert_eq!(fs::read(file).unwrap(), before);
    assert_eq!(fs::read_dir(home).unwrap().count(), 1);
}

#[cfg(target_os = "macos")]
#[test]
fn a_store_with_an_access_list_is_not_changed() {
    let (_root, home) = home();
    let path = home.join(NAME);
    private_file(&path);
    assert!(
        std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone allow read"])
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    let expected = home.canonicalize().unwrap().join(NAME);
    assert!(
        matches!(Store::open(&home, owner()), Err(Error::Private(host::Error::AccessList(rejected))) if rejected == expected)
    );
    assert!(fs::read(&path).unwrap().is_empty());
    assert_eq!(fs::read_dir(home).unwrap().count(), 1);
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
    let refused = Store::open(home, owner());
    assert!(
        matches!(&refused, Err(Error::Private(host::Error::NotPrivate { path, .. })) if *path == expected),
        "{name}: {:?}",
        refused.err()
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
    let talk = Talk::new(id, Format::builtin("decision").unwrap());
    save_open(db, &talk, request)
}

fn save_open(db: &mut Connection, talk: &Talk, request: &str) -> TalkId {
    let key = [22; 32];
    let tx = db.transaction().unwrap();
    let mut sum = insert_talk(&tx, talk, &key).unwrap();
    let decision = engine::decide(
        talk,
        Input::Open(Open {
            id: RequestId::new(request.into()).unwrap(),
            question: "Which road?",
            options: &["A wide road", "A narrow road"],
            seats: 3,
            width: 3,
            ruling: false,
            groups: 1,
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
    talk.id().clone()
}

#[test]
fn a_new_talk_has_rules_number_3_and_an_old_one_keeps_its_own() {
    let (_root, home) = home();
    let mut store = Store::open(&home, owner()).unwrap();
    let new = sample(&mut store.db, "tnew", "call-new");
    let mut talks = vec![(new, 3)];
    for (id, call, number) in [("told", "call-old", 1), ("tmid", "call-mid", 2)] {
        let id = TalkId::parse(id).unwrap();
        let format = Format::builtin("decision").unwrap();
        let old = Talk::saved(id, format, number).unwrap();
        talks.push((save_open(&mut store.db, &old, call), number));
    }
    for (id, number) in talks {
        assert_eq!(store.replay(&id).unwrap().unwrap().talk.rules(), number);
        let mut select = store
            .db
            .prepare(
                "SELECT rules FROM talk WHERE id=?1
                UNION SELECT json_extract(CAST(data AS TEXT), '$.rules') FROM entry WHERE talk=?1",
            )
            .unwrap();
        let saved = select.query_map([id.as_str()], |r| r.get(0)).unwrap();
        assert_eq!(saved.collect::<Result<Vec<u32>, _>>().unwrap(), [number]);
    }
}

/// Change the data of one row, and make each checksum of the talk again.
fn rewrite(db: &Connection, id: &TalkId, n: i64, change: impl Fn(&mut serde_json::Value)) {
    let (format, key, rules): ([u8; 32], [u8; 32], u32) = db
        .query_row(
            "SELECT format_sum, key, rules FROM talk WHERE id=?1",
            [id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    let mut sum = talk_sum(id, &format, rules, &key);
    let mut select = db.prepare(SELECT_ROWS).unwrap();
    let rows = select
        .query_map(params![id.as_str(), MAX_SQL_FIELD, MAX_ROWS], |r| {
            Ok(Fields::read(r).unwrap())
        })
        .unwrap();
    for mut row in rows.collect::<Result<Vec<_>, _>>().unwrap() {
        if row.n == n {
            let mut data = serde_json::from_slice(&row.data).unwrap();
            change(&mut data);
            row.data = serde_json::to_vec(&data).unwrap();
        }
        sum = row.sum(&sum);
        db.execute(
            "UPDATE entry SET data=?3, sum=?4 WHERE talk=?1 AND n=?2",
            params![row.id, row.n, row.data, sum],
        )
        .unwrap();
    }
    db.execute(
        "UPDATE talk SET tail_sum=?2 WHERE id=?1",
        params![id.as_str(), sum],
    )
    .unwrap();
}

#[test]
fn a_row_that_this_build_does_not_know_closes_the_talk() {
    let (_root, home) = home();
    let mut store = Store::open(&home, owner()).unwrap();
    let id = sample(&mut store.db, "tgrps", "call");
    rewrite(&store.db, &id, 1, |_| ());
    assert!(store.replay(&id).unwrap().is_some());
    // A talk with one group has the rows of a talk that knows no groups.
    let sql = "SELECT CAST(data AS TEXT) FROM entry WHERE talk=?1";
    let mut rows = store.db.prepare(sql).unwrap();
    let rows = rows.query_map([id.as_str()], |row| row.get::<_, String>(0));
    let rows: Vec<_> = rows.unwrap().collect::<Result<_, _>>().unwrap();
    assert!(rows.iter().any(|row| row.contains("\"discussion\":[")));
    let has_groups = |row: &String| row.contains("\"groups\"") || row.contains("\"more\"");
    assert!(!rows.iter().any(has_groups));

    // The start row has the deal of one group.
    for field in ["teams", "groups"] {
        rewrite(&store.db, &id, 1, |data| {
            data["value"]["Open"][field] = 2.into();
        });
        assert!(matches!(store.replay(&id), Err(Error::Damage)), "{field}");
        rewrite(&store.db, &id, 1, |data| {
            let open = data["value"]["Open"].as_object_mut().unwrap();
            open.remove(field).unwrap();
        });
        assert!(store.replay(&id).unwrap().is_some());
    }

    for n in [1, 4] {
        rewrite(&store.db, &id, n, |data| data["rules"] = 4.into());
        assert!(matches!(store.replay(&id), Err(Error::Damage)), "{n}");
        rewrite(&store.db, &id, n, |data| data["rules"] = 3.into());
        assert!(store.replay(&id).unwrap().is_some());
    }
}

#[test]
fn a_talk_with_a_higher_rules_number_is_newer_and_not_damaged() {
    let (_root, home) = home();
    let mut store = Store::open(&home, owner()).unwrap();
    let id = sample(&mut store.db, "tnext", "call-1");
    let good = sample(&mut store.db, "tgood", "call-2");
    let set = "UPDATE talk SET rules=?2 WHERE id=?1";
    for number in [4, i64::from(u32::MAX) + 1, i64::MAX] {
        store.db.execute(set, params![id.as_str(), number]).unwrap();
        assert!(matches!(store.replay(&id), Err(Error::NewerTalk)));
        let mut talks = Vec::new();
        let done = store.verify(None, |name, check| talks.push((name.to_owned(), check)));
        assert!(done.unwrap());
        assert!(
            matches!(talks.as_slice(), [(a, Ok(())), (b, Err(Error::NewerTalk))]
            if a == good.as_str() && b == id.as_str())
        );
    }
    for number in [-1, 0, 1, 2] {
        store.db.execute(set, params![id.as_str(), number]).unwrap();
        assert!(matches!(store.replay(&id), Err(Error::Damage)), "{number}");
    }
}

#[test]
fn verify_finds_changed_lost_or_moved_rows_without_touching_other_talks() {
    let mut missed = Vec::new();
    for sql in [
        "UPDATE entry SET at = at + 1 WHERE talk=?1 AND n=4",
        "UPDATE entry SET door = 'relay' WHERE talk=?1 AND n=1",
        "UPDATE body SET text = 'Changed.' WHERE talk=?1 AND n=2",
        "DELETE FROM entry WHERE talk=?1 AND n=3",
        "DELETE FROM entry WHERE talk=?1 AND n=4",
        "INSERT INTO entry SELECT talk, 41, run, ord, step, lap, panel, grp, seat, slot, rev, part, act, kind, late, at, used, door, rid, hash, sum, data FROM entry WHERE talk=?1 AND n=4",
        "INSERT INTO body VALUES (?1, 41, zeroblob(32), 'Another line.')",
        "UPDATE talk SET ended=1 WHERE id=?1",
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
        let files = [home.join(NAME), home.join("hall.db-wal")];
        let before = files.each_ref().map(|path| fs::read(path).unwrap());
        let reader = Store::reader(&home, owner()).unwrap();
        let mut checked = Vec::new();
        reader
            .verify(None, |id, result| {
                assert!(matches!(result, Ok(()) | Err(Error::Damage)));
                checked.push((id.to_owned(), result.is_ok()))
            })
            .unwrap();
        if checked
            != [
                (bad.as_str().to_owned(), false),
                (good.as_str().to_owned(), true),
            ]
            || !matches!(reader.replay(&bad), Err(Error::Damage))
        {
            missed.push(sql);
        }
        assert_eq!(files.each_ref().map(|path| fs::read(path).unwrap()), before);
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
    assert!(missed.is_empty(), "Rows not reported: {missed:?}");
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

fn first_page(db: &Connection, name: &str) -> (u64, usize) {
    let (page, size): (i64, i64) = db.query_row(
        "SELECT pageno, pgsize FROM dbstat WHERE name=?1 AND pagetype='leaf' ORDER BY path LIMIT 1",
        [name],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    (page.try_into().unwrap(), size.try_into().unwrap())
}

#[test]
fn verify_reports_a_damaged_leaf_and_counts_the_healthy_talk() {
    use std::os::unix::fs::FileExt;
    let (_root, home) = home();
    let path = home.join(NAME);
    private_file(&path);
    Connection::open(&path)
        .unwrap()
        .execute_batch("PRAGMA page_size=512; VACUUM")
        .unwrap();
    let mut store = Store::open(&home, owner()).unwrap();
    let bad = sample(&mut store.db, "taaaa", "call-a");
    let mut saved = store.replay(&bad).unwrap().unwrap();
    let mut previous = follow(&store.db, &bad).unwrap();
    for n in 0..24 {
        let text = format!("Check road number {n}.");
        let decision = engine::decide(
            &saved.talk,
            Input::Order(engine::GiveOrder {
                id: RequestId::new(format!("order-{n}")).unwrap(),
                track: MAIN,
                actor: engine::Control::Terminal,
                text: &text,
                from: None,
                retire: None,
            }),
            &Env {
                at: 123_457,
                since_last: Duration::ZERO,
                key: &saved.key,
                seed: &[42; 32],
            },
        )
        .unwrap();
        for row in decision.drafts {
            previous = append(&store.db, &row, &previous).unwrap();
            row.apply(&mut saved.talk).unwrap();
        }
    }
    assert!(store.replay(&bad).unwrap().is_some());
    let good = sample(&mut store.db, "tzzzz", "call-z");
    let (page, size) = first_page(&store.db, "entry");
    drop(store);
    OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .write_all_at(&[0], (page - 1) * size as u64)
        .unwrap();
    let store = Store::reader(&home, owner()).unwrap();
    assert!(store.replay(&bad).is_err());
    assert!(store.replay(&good).unwrap().is_some());
    let mut talks = Vec::new();
    let result = store.verify(None, |id, check| talks.push((id.to_owned(), check.is_ok())));
    assert_eq!(
        talks,
        [(bad.as_str().into(), false), (good.as_str().into(), true)]
    );
    assert!(matches!(result, Err(Error::Damage)));
}

#[test]
fn verify_reports_a_changed_index_entry_with_healthy_rows() {
    use std::os::unix::fs::FileExt;
    let (_root, home) = home();
    let path = home.join(NAME);
    let mut store = Store::open(&home, owner()).unwrap();
    let good = sample(&mut store.db, "tgood", "first-request");
    let (page, size) = first_page(&store.db, "one_open");
    drop(store);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    let offset = (page - 1) * size as u64;
    let mut bytes = vec![0; size];
    file.read_exact_at(&mut bytes, offset).unwrap();
    let at = bytes
        .windows(b"first-request".len())
        .position(|bytes| bytes == b"first-request")
        .unwrap();
    file.write_all_at(b"other-request", offset + at as u64)
        .unwrap();
    let store = Store::reader(&home, owner()).unwrap();
    assert!(store.replay(&good).unwrap().is_some());
    assert!(matches!(
        store.verify(None, |_, result| result.unwrap()),
        Err(Error::Damage)
    ));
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
                version: saved.talk.rules(),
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
