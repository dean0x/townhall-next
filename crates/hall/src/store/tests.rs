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
    let _store = Store::open(&home).unwrap();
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
        assert!(Store::open(&home).is_err());
        assert_eq!(fs::read(&file).unwrap(), before);
        assert_eq!(fs::read_dir(home).unwrap().count(), 1);
    }
}

#[test]
fn rejects_links_modes_and_side_files_before_a_write() {
    let (_root, home) = home();
    let path = home.join("hall.db");
    let target = home.join("target");
    private_file(&target);
    symlink(&target, &path).unwrap();
    assert!(Store::open(&home).is_err());
    assert_eq!(fs::metadata(&target).unwrap().len(), 0);
    fs::remove_file(&path).unwrap();
    fs::hard_link(&target, &path).unwrap();
    assert!(Store::open(&home).is_err());
    fs::remove_file(&path).unwrap();
    private_file(&path);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    assert!(Store::open(&home).is_err());
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    for suffix in ["journal", "wal", "shm"] {
        let side = home.join(format!("hall.db-{suffix}"));
        fs::File::create(&side).unwrap();
        fs::set_permissions(&side, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(Store::open(&home).is_err());
        assert_eq!(fs::metadata(&path).unwrap().len(), 0);
        fs::remove_file(side).unwrap();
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
        "UPDATE body SET text = 'Changed.' WHERE talk=?1 AND n=2",
        "DELETE FROM entry WHERE talk=?1 AND n=4",
        "UPDATE entry SET n=n+100 WHERE talk=?1 AND n IN(3,4); UPDATE entry SET n=107-n WHERE talk=?1 AND n>=100;",
    ] {
        let (_root, home) = home();
        let mut store = Store::open(&home).unwrap();
        let bad = sample(&mut store.db, "tbad", "call1");
        let good = sample(&mut store.db, "tgood", "call2");
        store.verify(None, |_, result| result.unwrap()).unwrap();
        store.db.pragma_update(None, "foreign_keys", false).unwrap();
        for statement in sql.split(';').filter(|s| !s.trim().is_empty()) {
            store.db.execute(statement, [bad.as_str()]).unwrap();
        }
        let reader = Store::reader(&home).unwrap();
        let mut checked = Vec::new();
        reader
            .verify(None, |id, result| {
                checked.push((id.clone(), result.is_ok()))
            })
            .unwrap();
        assert_eq!(
            checked,
            [(bad.clone(), false), (good.clone(), true)],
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
fn sqlite_refuses_each_duplicate_key_even_with_a_different_row_number() {
    let (_root, home) = home();
    let mut store = Store::open(&home).unwrap();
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
    assert!(matches!(Store::open(&copy), Err(Error::Newer)));
    for name in [NAME, "hall.db-wal"] {
        assert_eq!(
            fs::read(copy.join(name)).unwrap(),
            fs::read(source.join(name)).unwrap()
        );
    }
    assert!(!copy.join("hall.db-shm").exists());
}
