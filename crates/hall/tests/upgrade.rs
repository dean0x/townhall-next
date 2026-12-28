//! Talks that an older build saved replay and go on in this build.
mod support;

use std::fmt::Display;
use std::fs::OpenOptions;
use std::io::{Seek, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::process::{Command, Stdio};

use hall_core::entry::{Data, SeatId, TalkId};
use hall_core::integrity::word;
use hall_core::talk::Payload;
use rusqlite::Connection;
use serde_json::{Value, json};
use support::Home;

/// The store that the build of commit 3a7629a saved, as SQL text. All texts in it are invented.
const STORE: &str = include_str!("fixtures/m1-store.sql");
/// What that build printed and the tests need: talks, words, and the codes of acts that were open.
const PRINTED: &str = include_str!("fixtures/m1-codes.txt");
const TALKS: [&str; 5] = ["ended", "first", "debts", "ruling", "order"];
/// A review that waits in its vote, with one vote of three. A build with rules number 2 saved it,
/// before a vote could name findings as the same.
const REVIEW_STORE: &str = include_str!("fixtures/rules2-review.sql");
const REVIEW_PRINTED: &str = include_str!("fixtures/rules2-review-codes.txt");

struct Old {
    talk: &'static str,
    home: Home,
}

impl Old {
    /// Put the saved store into a new home, in the form in which the process keeps it.
    fn new(talk: &'static str) -> Self {
        let home = Home::new();
        support::make_dir(&home.path, 0o700);
        let file = home.path.join("hall.db");
        must(
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&file),
        );
        let db = must(Connection::open(&file));
        let mode: String = must(db.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0)));
        assert_eq!(mode, "wal");
        let store = if talk == "review" {
            REVIEW_STORE
        } else {
            STORE
        };
        must(db.execute_batch(store));
        must(db.pragma_update(None, "user_version", 1));
        drop(db);
        Self { talk, home }
    }

    fn id(&self) -> &'static str {
        printed(self.talk, "talk")
    }

    fn call(&self, args: &[&str]) -> Value {
        answer(self.home.command(args).arg("--json"), "")
    }

    fn say(&self, code: &str, head: &[&str], body: &str) {
        let mut command = self.home.command(&["say", "--json", code]);
        answer(command.args(head), body);
    }

    /// Act with a new card that the word of the older build gets.
    fn act(&self, seat: &str, head: &[&str]) {
        let card = self.call(&["next", printed(self.talk, seat)]);
        self.say(some(card["data"]["code"].as_str()), head, "");
    }

    /// The seats that owe an answer. The hall lists them by lot.
    fn due(&self) -> Vec<u64> {
        let due = self.call(&["due", self.id()]);
        let seats = some(due["data"]["seats"].as_array()).iter();
        let mut seats: Vec<_> = seats.map(|seat| some(seat.as_u64())).collect();
        seats.sort_unstable();
        seats
    }

    fn result(&self) -> Value {
        self.call(&["result", self.id()])["data"].clone()
    }

    fn db(&self) -> Connection {
        must(Connection::open(self.home.path.join("hall.db")))
    }
}

/// Each rules number that the store holds for a talk, in its head and in its rows.
fn rules(db: &Connection, talk: &str) -> Vec<u32> {
    let mut select = must(db.prepare(
        "SELECT rules FROM talk WHERE id=?1
        UNION SELECT json_extract(CAST(data AS TEXT), '$.rules') FROM entry WHERE talk=?1",
    ));
    let rows = must(select.query_map([talk], |row| row.get(0)));
    must(rows.collect())
}

#[track_caller]
fn must<T, E: Display>(result: Result<T, E>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("{error}"),
    }
}

#[track_caller]
fn some<T>(value: Option<T>) -> T {
    let Some(value) = value else {
        panic!("Expected a value.");
    };
    value
}

fn printed(talk: &str, key: &str) -> &'static str {
    let mut lines = PRINTED.lines().chain(REVIEW_PRINTED.lines());
    some(lines.find_map(|line| {
        line.strip_prefix(talk)?
            .strip_prefix(' ')?
            .strip_prefix(key)?
            .strip_prefix(' ')
    }))
}

#[track_caller]
fn answer(command: &mut Command, body: &str) -> Value {
    let mut input = must(tempfile::tempfile());
    must(input.write_all(body.as_bytes()));
    must(input.rewind());
    let out = support::output_with_input(command, input.into());
    assert!(out.status.success(), "{out:?}");
    must(serde_json::from_slice(&out.stdout))
}

/// The sum of the points of each option, and the number of ballots: together they are the means.
fn count(vote: &Value) -> (Vec<(&str, u64)>, usize) {
    let points = some(vote["points"].as_array()).iter();
    (
        points
            .map(|line| (some(line["option"].as_str()), some(line["sum"].as_u64())))
            .collect(),
        some(vote["counted"].as_array()).len(),
    )
}

#[test]
fn each_old_talk_replays_and_verify_finds_no_damage() {
    let old = Old::new("first");
    let _server = old.home.serve();
    for name in TALKS {
        old.call(&["verify", printed(name, "talk")]);
    }
    old.call(&["verify"]);
}

#[test]
fn a_saved_row_of_an_old_talk_keeps_its_bytes() {
    let old = Old::new("first");
    let db = old.db();
    let mut select = must(db.prepare("SELECT data FROM entry"));
    let rows = must(select.query_map([], |row| row.get::<_, Vec<u8>>(0)));
    let mut count = 0;
    for bytes in rows.map(must) {
        let data: Data<Payload> = must(serde_json::from_slice(&bytes));
        let again = must(serde_json::to_vec(&data));
        assert!(again == bytes, "{}", String::from_utf8_lossy(&bytes));
        count += 1;
    }
    assert!(count > 100, "{count}");
}

#[test]
fn an_ended_talk_keeps_its_result() {
    let old = Old::new("ended");
    let db = Connection::open(old.home.path.join("hall.db")).unwrap();
    let saved: String = db
        .query_row(
            "SELECT CAST(data AS TEXT) FROM entry WHERE talk = ?1 AND kind = 'result'",
            [old.id()],
            |row| row.get(0),
        )
        .unwrap();
    db.close().unwrap();
    let saved: Value = serde_json::from_str(&saved).unwrap();
    let saved = &saved["value"]["Result"];

    let _server = old.home.serve();
    let shown = old.result();
    for result in [saved, &shown] {
        assert_eq!(result["outcome"], "ANSWERED");
        assert_eq!(
            count(&result["first"]),
            (vec![("A", 9), ("B", 22), ("C", 19), ("D", 18)], 3)
        );
        assert_eq!(
            count(&result["last"]),
            (vec![("A", 6), ("B", 25), ("C", 14), ("D", 17)], 3)
        );
    }
}

#[test]
fn a_talk_in_its_first_vote_goes_on_to_a_result() {
    let old = Old::new("first");
    let _server = old.home.serve();
    assert_eq!(old.due(), [3, 4]);
    old.say(
        printed("first", "act-s3"),
        &["score", "A=2", "B=8"],
        "The gate is loud.",
    );
    old.say(printed("first", "act-s4"), &["score", "A=6", "B=5"], "");
    for seat in ["s1", "s2", "s3", "s4"] {
        old.act(seat, &["pass"]);
    }
    old.act("s1", &["score", "A=6", "B=7"]);
    old.act("s2", &["score", "A=3", "B=8"]);
    old.act("s3", &["score", "A=2", "B=9"]);
    old.act("s4", &["score", "A=5", "B=4"]);
    let result = old.result();
    assert_eq!(result["outcome"], "ANSWERED");
    assert_eq!(count(&result["first"]), (vec![("A", 15), ("B", 17)], 3));
    assert_eq!(count(&result["last"]), (vec![("A", 16), ("B", 28)], 4));
    old.call(&["verify", old.id()]);
}

#[test]
fn a_talk_with_open_debts_goes_on_to_a_result() {
    let old = Old::new("debts");
    let _server = old.home.serve();
    assert_eq!(old.due(), [3, 4]);
    old.say(
        printed("debts", "act-s3"),
        &["answer"],
        "answer --to e54 --because e12\nThe fee can start this month.\n",
    );
    old.say(
        printed("debts", "act-s4"),
        &["answer"],
        "answer --to e50\nThat is right. These members can pay later.\n",
    );
    old.act("s1", &["score", "A=8", "B=4"]);
    old.act("s2", &["score", "A=7", "B=6"]);
    old.act("s3", &["score", "A=9", "B=2"]);
    old.act("s4", &["score", "A=4", "B=7"]);
    old.act("s5", &["pass"]);
    let result = old.result();
    assert_eq!(result["outcome"], "ANSWERED");
    assert_eq!(count(&result["first"]), (vec![("A", 23), ("B", 18)], 4));
    assert_eq!(count(&result["last"]), (vec![("A", 28), ("B", 19)], 4));
    assert_eq!(result["open_objections"], json!([]));
    old.call(&["verify", old.id()]);
}

#[test]
fn an_old_talk_keeps_its_rules_number_and_a_new_one_gets_the_next() {
    let old = Old::new("first");
    let server = old.home.serve();
    old.say(printed("first", "act-s3"), &["score", "A=2", "B=8"], "");
    old.act("s4", &["pass"]);
    let new = old.call(&[
        "open",
        "decision",
        "Which gate opens first?",
        "--seats",
        "3",
    ]);
    drop(server);
    let db = old.db();
    assert_eq!(rules(&db, old.id()), [1]);
    assert_eq!(rules(&db, some(new["data"]["talk"].as_str())), [3]);
}

#[test]
fn a_review_with_the_old_vote_goes_on_and_takes_no_same() {
    let old = Old::new("review");
    let _server = old.home.serve();
    let word = printed("review", "s2");
    let card = old.call(&["next", word]);
    let text = some(card["text"].as_str());
    assert!(text.contains("\nhall say "), "{text}");
    assert!(!text.contains("--same"), "{text}");
    let code = some(card["data"]["code"].as_str());
    let mut same = old
        .home
        .command(&["say", code, "score", "A=9", "B=8", "C=3"]);
    same.args(["--same", "A=B"]);
    let out = support::output_with_input(&mut same, Stdio::null());
    let refused = "The part --same is not valid here. Leave it out.\n";
    assert!(support::text(&out.stderr).starts_with(refused), "{out:?}");
    assert_eq!(out.status.code(), Some(2));
    old.say(code, &["score", "A=9", "B=8", "C=3"], "");
    old.act("s3", &["score", "A=8", "B=9", "C=2"]);
    let result = old.result();
    assert_eq!(result["outcome"], "ANSWERED");
    // Three votes: A has 26 points, B has 25 and C has 8.
    let sums: Vec<_> = some(result["last"]["points"].as_array())
        .iter()
        .map(|points| some(points["sum"].as_i64()))
        .collect();
    assert_eq!(sums, [26, 25, 8]);
    assert_eq!(result.get("same"), None);
    let short = old.home.run(&["result", old.id()]);
    let short = support::text(&short.stdout);
    assert!(
        short.contains("\n3 findings. The heaviest: A 8.7, B 8.3, C 2.7.\n"),
        "{short}"
    );
    let verified = old.home.run(&["verify", old.id()]);
    assert_eq!(verified.status.code(), Some(0), "{verified:?}");
    assert_eq!(rules(&old.db(), old.id()), [2]);
}

const NEWER: &str = "A newer hall wrote this talk.";

#[test]
fn a_talk_of_a_newer_hall_shows_only_that_and_other_talks_go_on() {
    let old = Old::new("first");
    let (open, ended) = (printed("ruling", "talk"), printed("ended", "talk"));
    let db = old.db();
    let state = |db: &Connection| -> (u32, u32, Vec<u8>, i64) {
        let sql = "SELECT ended, tail_n, tail_sum, (SELECT count(*) FROM entry WHERE talk=?1)
            FROM talk WHERE id=?1";
        let read =
            |row: &rusqlite::Row<'_>| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?));
        must(db.query_row(sql, [open], read))
    };
    for talk in [open, ended] {
        let sql = "UPDATE talk SET rules=4 WHERE id=?1";
        assert_eq!(must(db.execute(sql, [talk])), 1);
    }
    let before = state(&db);
    let key = must(db.query_row("SELECT key FROM talk WHERE id=?1", [open], |r| r.get(0)));
    drop(db);
    let seat = word(&some(TalkId::parse(open)), SeatId::new(1), &key);
    let (seat, lead) = (seat.as_str(), printed("ruling", "lead"));
    let code = format!("{open}-s1-3.1-o0.0-00000000");
    let server = old.home.serve();

    let run = printed("ruling", "run");
    for (args, exit) in [
        (&["join", seat][..], 5),
        (&["next", seat], 5),
        (&["next", seat, "--wait"], 5),
        (&["read", seat, "1"], 5),
        (&["read", seat, "e1"], 5),
        (&["say", &code, "pass"], 5),
        (&["order", "Look again.", "--talk", open, "--lead", lead], 5),
        (&["rule", run, "B", "--lead", lead], 5),
        (&["stop", open, "--lead", lead], 5),
        (&["silent", open, "s1", "--lead", lead], 5),
        (&["run", open, "--claude", "haiku=3", "--lead", lead], 5),
        (&["due", open], 5),
        (&["due", open, "--words", "--lead", lead], 5),
        (&["result", open], 5),
        (&["result", ended], 5),
        (&["why", open], 5),
        (&["why", ended, "e1"], 5),
        (&["watch", open], 5),
        (&["watch", open, "--follow"], 5),
        (&["watch", ended], 5),
        (&["verify", open], 1),
        (&["verify", ended], 1),
    ] {
        let out = support::output_with_input(&mut old.home.command(args), Stdio::null());
        assert_eq!(support::text(&out.stderr), format!("{NEWER}\n"), "{args:?}");
        assert_eq!((out.status.code(), out.stdout.len()), (Some(exit), 0));
        let mut json = old.home.command(args);
        let out = support::output_with_input(json.arg("--json"), Stdio::null());
        let shown: Value = must(serde_json::from_slice(&out.stderr));
        assert_eq!(
            (&shown["text"], &shown["data"]),
            (&json!(NEWER), &json!(null))
        );
    }

    let watch = old.home.run(&["watch"]);
    let lines = support::text(&watch.stdout);
    let about: Vec<_> = lines.lines().filter(|line| line.contains(open)).collect();
    assert_eq!(about, [format!("{open}: {NEWER}")]);
    let verify = old.home.run(&["verify"]);
    assert_eq!(verify.status.code(), Some(1));
    assert_eq!(
        support::text(&verify.stderr),
        format!(
            "Checked 3 talks. No damage found.\n{open}: {NEWER}\n{ended}: {NEWER}\nRun hall watch.\n"
        )
    );

    old.say(printed("first", "act-s3"), &["score", "A=2", "B=8"], "");
    old.act("s4", &["score", "A=6", "B=5"]);
    assert_eq!(old.due(), [1, 2, 3, 4]);
    drop(server);
    assert!(!old.home.path.join(format!("{open}.words")).exists());
    assert_eq!(state(&old.db()), before);
}

#[test]
fn a_talk_that_waits_for_its_ruling_takes_it() {
    let old = Old::new("ruling");
    let _server = old.home.serve();
    let open = old.result();
    assert_eq!(open["outcome"], Value::Null);
    let lead = printed("ruling", "lead");
    old.call(&["rule", printed("ruling", "run"), "B", "--lead", lead]);
    let ruled = old.result();
    assert_eq!(ruled["outcome"], "RULED");
    assert_eq!(ruled["ruling"][1], "B");
    for result in [open, ruled] {
        assert_eq!(count(&result["first"]), (vec![("A", 20), ("B", 17)], 3));
        assert_eq!(count(&result["last"]), (vec![("A", 17), ("B", 7)], 2));
    }
    old.call(&["verify", old.id()]);
}

#[test]
fn a_talk_after_an_order_counts_only_the_votes_after_it() {
    let old = Old::new("order");
    let _server = old.home.serve();
    assert_eq!(old.due(), [2, 3, 4]);
    old.say(
        printed("order", "act-s2"),
        &["score", "A=4", "B=2", "C=9", "--because", "e13"],
        "Herbs need less sun.",
    );
    old.say(
        printed("order", "act-s3"),
        &["score", "A=6", "B=1", "C=7"],
        "",
    );
    old.say(
        printed("order", "act-s4"),
        &["score", "A=3", "B=5", "C=8"],
        "",
    );
    for seat in ["s1", "s2", "s3", "s4"] {
        old.act(seat, &["pass"]);
    }
    for seat in ["s1", "s2", "s3", "s4"] {
        old.act(seat, &["score", "A=5", "B=3", "C=8"]);
    }
    let result = old.result();
    assert_eq!(result["outcome"], "ANSWERED");
    assert_eq!(
        count(&result["first"]),
        (vec![("A", 18), ("B", 11), ("C", 32)], 4)
    );
    assert_eq!(
        count(&result["last"]),
        (vec![("A", 20), ("B", 12), ("C", 32)], 4)
    );
    old.call(&["verify", old.id()]);
}
