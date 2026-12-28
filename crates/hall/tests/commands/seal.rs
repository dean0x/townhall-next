use std::collections::BTreeSet;
use std::fs;
use std::process::Output;

use crate::{Home, Value, answer, code, json, open, run, say, without_clock};

const KEYS: &[&str] = &[
    "exit",
    "text",
    "data",
    "pages",
    "code",
    "talk",
    "run",
    "step",
    "lap",
    "seats",
    "holding",
    "answered",
    "ruling",
    "order",
    "next",
    "ready",
    "outcome",
    "first",
    "last",
    "ruling_reason",
    "against_text",
    "open_objections",
    "open_objection_texts",
    "options",
    "name",
    "facts_not_shown",
    "no_answer",
];
const EMPTY: &[&str] = &["first", "last", "outcome", "against_text", "ruling_reason"];

fn sealed_keys(value: &Value) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                let due_field = fields.contains_key("holding")
                    && match key.as_str() {
                        "asked" => value.as_u64().is_some_and(|n| n <= 500),
                        "kind" => matches!(value.as_str(), Some("collect" | "discuss" | "vote")),
                        "left" => value.is_u64(),
                        "ends" => matches!(value.as_str(), Some("step" | "talk")),
                        _ => false,
                    };
                assert!(
                    KEYS.contains(&key.as_str()) || due_field,
                    "Unexpected key: {key}"
                );
                if EMPTY.contains(&key.as_str()) {
                    assert!(value.is_null(), "Nonempty field: {key}");
                }
                sealed_keys(value);
            }
        }
        Value::Array(values) => values.iter().for_each(sealed_keys),
        _ => (),
    }
}

fn raw(output: &Output) -> Vec<u8> {
    [&output.stdout[..], &output.stderr[..]].concat()
}

fn lacks(bytes: &[u8], marker: &str, command: &str) {
    let shown = bytes
        .windows(marker.len())
        .any(|window| window == marker.as_bytes());
    assert!(!shown, "{command} shows a sealed value.");
}

fn both(home: &Home, args: &[&str], exit: i32, hidden: &[&str]) -> [String; 2] {
    [false, true].map(|structured| {
        let mut command = home.command(args);
        if structured {
            command.arg("--json");
        }
        let output = super::output(&mut command);
        for marker in hidden {
            lacks(&raw(&output), marker, args[0]);
        }
        if structured {
            sealed_keys(&json(&output, exit));
        }
        answer(&output, exit).to_owned()
    })
}

fn id(receipt: &str) -> &str {
    receipt
        .lines()
        .next()
        .unwrap_or_default()
        .split_ascii_whitespace()
        .find_map(|word| {
            let word = word.trim_end_matches(['.', ':']);
            let digits = word.strip_prefix('e')?;
            (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())).then_some(word)
        })
        .unwrap_or_else(|| panic!("The receipt has no entry ID."))
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_else(|| panic!("Expected text."))
}

struct Talk<'a> {
    home: &'a Home,
    talk: &'a str,
    lead: &'a str,
    words: Vec<&'a str>,
}

impl<'a> Talk<'a> {
    fn new(home: &'a Home, opened: &'a Value) -> Self {
        Self {
            home,
            talk: string(&opened["talk"]),
            lead: string(&opened["lead"]),
            words: opened["seats"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|seat| string(&seat["word"]))
                .collect(),
        }
    }

    fn act(&self, seat: usize, head: &[&str], body: &str) -> String {
        self.cast(seat, head, body).1
    }

    fn cast(&self, seat: usize, head: &[&str], body: &str) -> (String, String) {
        let used = code(self.home, self.words[seat]);
        let receipt = say(self.home, &used, head, body, 0);
        (used, id(&receipt).to_owned())
    }

    fn pass(&self, seats: &[usize]) {
        for &seat in seats {
            self.act(seat, &["pass"], "");
        }
    }

    fn inspect(&self, entry: &str, marker: &str, score: Option<&str>) {
        let mut hidden = vec![marker];
        hidden.extend(score);
        for (i, word) in self.words.iter().enumerate() {
            let secret = if i == 0 { &[][..] } else { &hidden[..] };
            both(self.home, &["join", word], 0, secret);
            both(self.home, &["next", word], 0, secret);
            let read = both(
                self.home,
                &["read", word, entry],
                if i == 0 { 0 } else { 2 },
                secret,
            );
            if i == 0 {
                for bytes in read {
                    assert!(bytes.contains(marker));
                    if let Some(score) = score {
                        assert!(bytes.contains(score));
                    }
                }
            }
        }
        for (args, exit) in self.open_views(entry) {
            both(self.home, &args, exit, &hidden);
        }
    }

    fn open_views<'b>(&'b self, entry: &'b str) -> [(Vec<&'b str>, i32); 7] {
        [
            (vec!["due", self.talk], 0),
            (vec!["watch", self.talk], 0),
            (vec!["result", self.talk], 3),
            (vec!["result", self.talk, "--details"], 3),
            (vec!["result", self.talk, "--same", "A=B"], 3),
            (vec!["why", self.talk], 0),
            (vec!["why", self.talk, entry], 0),
        ]
    }

    fn other_views(&self, entry: &str) -> Vec<String> {
        let views = self
            .open_views(entry)
            .into_iter()
            .chain(self.words[1..].iter().flat_map(|word| {
                [
                    (vec!["join", word], 0),
                    (vec!["next", word], 0),
                    (vec!["read", word, "1"], 0),
                    (vec!["read", word, entry], 2),
                ]
            }));
        views
            .flat_map(|(args, exit)| both(self.home, &args, exit, &[]).map(stable))
            .collect()
    }

    fn refusals(&self, used: &str, entry: &str, hidden: &[&str], run_no: u32) {
        let t = self.talk;
        let unused = code(self.home, self.words[1]);
        for structured in [false, true] {
            let mut retry = self.home.command(&["say", used, "fact"]);
            retry.env("AI_AGENT", "1");
            if structured {
                retry.arg("--json");
            }
            let retry = super::say_output(&mut retry, "This is a different answer.");
            lacks(&raw(&retry), "This is a different answer.", "say");
            if structured {
                let reply = json(&retry, 0);
                sealed_keys(&reply);
                assert_eq!(id(string(&reply["text"])), entry);
            } else {
                assert_eq!(id(answer(&retry, 0)), entry);
            }
        }
        for (args, exit) in [
            (vec!["help"], 0),
            (vec!["format"], 0),
            (vec!["serve"], 0),
            (vec!["serve", "--stop"], 5),
            (vec!["run", t, "--claude", "opus=1"], 5),
            (vec!["run", t, "--claude", "opus=1", "--lead", self.lead], 2),
            (vec!["verify", t], 0),
            (vec!["due", t, "--words"], 5),
            (vec!["order", "Change the brief.", "--talk", t], 5),
            (vec!["stop", t], 5),
            (vec!["silent", t, "s2"], 5),
            (
                vec!["rule", &format!("{t}-o{run_no}"), "A", "--lead", self.lead],
                3,
            ),
            (
                vec![
                    "open",
                    "decision",
                    "Where should we keep the cache?",
                    "--seats",
                    "3",
                ],
                3,
            ),
            (vec!["open", "decision", "Another room?"], 2),
            (vec!["ask", "Where should we keep the cache?"], 2),
            (vec!["say", used, "pass"], 0),
            (
                vec![
                    "say",
                    &unused,
                    "score",
                    "A=5",
                    "B=3",
                    "C=6",
                    "--because",
                    entry,
                ],
                2,
            ),
            (vec!["say", &unused, "wrong"], 2),
        ] {
            if args[0] == "say" && args[1] == used {
                // The used act code belongs to the writer of the sealed text.
                both(self.home, &args, exit, &[]);
            } else {
                both(self.home, &args, exit, hidden);
            }
        }
    }

    fn log_lacks(&self, marks: &[&str]) {
        let log =
            fs::read(self.home.path.join("serve.log")).unwrap_or_else(|error| panic!("{error}"));
        for marker in marks.iter().chain(&self.words).chain([&self.lead]) {
            lacks(&log, marker, "serve.log");
        }
    }
}

fn stable(mut bytes: String) -> String {
    // The random here-document word changes on each card, and the seconds change with the clock.
    if let Some((_, tail)) = bytes.split_once("<<'")
        && let Some((end, _)) = tail.split_once('\'')
    {
        bytes = bytes.replace(end, "ENDWORD");
    }
    without_clock(bytes)
}

#[test]
fn real_commands_keep_values_sealed_until_release() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let opened = open(&home);
    let play = Talk::new(&home, &opened);
    let help = run(&home, &["help"], 0);
    let names: BTreeSet<_> = help
        .lines()
        .filter_map(|line| {
            line.strip_prefix("  hall ")?
                .split_ascii_whitespace()
                .next()
        })
        .collect();
    assert_eq!(
        names,
        BTreeSet::from([
            "ask", "due", "format", "help", "join", "next", "open", "order", "read", "result",
            "rule", "run", "say", "serve", "silent", "stop", "verify", "watch", "why",
        ])
    );

    let fact = "Quartz first meter point";
    let (used, fact_id) = play.cast(0, &["fact"], fact);
    play.inspect(&fact_id, fact, None);
    play.refusals(&used, &fact_id, &[fact], 0);
    play.pass(&[1, 2]);
    let option = "Quartz extra cache option";
    let (used, option_id) = play.cast(0, &["option"], option);
    play.inspect(&option_id, option, None);
    play.refusals(&used, &option_id, &[option], 0);
    play.pass(&[1, 2]);

    let first = "Quartz shared first reason";
    let scores = ["score", "A=2", "B=9", "C=1", "D=3"];
    let (used, old) = play.cast(0, &scores, first);
    play.inspect(&old, first, Some("A=2 B=9 C=1 D=3"));
    play.refusals(&used, &old, &[first, "A=2 B=9 C=1 D=3"], 0);
    play.act(1, &["score", "A=4", "B=2", "C=8", "D=3"], first);
    let before = play.other_views(&old);
    let new = play.act(0, &["score", "A=9", "B=4", "C=1", "D=3"], first);
    assert_eq!(before, play.other_views(&old));
    assert!(run(&home, &["read", play.words[0], &new], 0).contains("A=9 B=4 C=1 D=3"));
    play.act(2, &scores, "Quartz last seat first reason");
    play.pass(&[0, 1, 2]);

    let last = "Quartz last vote reason";
    let old_scores = ["score", "A=7", "B=0", "C=4", "D=2"];
    let old_values = [last, "A=7 B=0 C=4 D=2"];
    let (used, last_id) = play.cast(0, &old_scores, last);
    play.inspect(&last_id, last, Some(old_values[1]));
    play.refusals(&used, &last_id, &old_values, 0);
    let stale = code(&home, play.words[1]);
    run(
        &home,
        &[
            "order",
            "Check the result again.",
            "--talk",
            play.talk,
            "--lead",
            play.lead,
        ],
        0,
    );
    both(&home, &["say", &stale, "pass"], 4, &old_values);
    let restarted = "Quartz restarted vote reason";
    let (used, restarted_id) = play.cast(0, &scores, restarted);
    play.inspect(&restarted_id, restarted, Some("A=2 B=9 C=1 D=3"));
    play.refusals(&used, &restarted_id, &[restarted, "A=2 B=9 C=1 D=3"], 1);
    play.act(1, &scores, "Quartz second restart reason");
    for word in &play.words[1..] {
        both(&home, &["join", word], 0, &old_values);
        both(&home, &["next", word], 0, &old_values);
        both(&home, &["read", word, &last_id], 2, &old_values);
    }
    for (args, exit) in play.open_views(&last_id) {
        both(&home, &args, exit, &old_values);
    }
    play.log_lacks(&[fact, option, first, last, restarted, old_values[1]]);
    play.act(2, &scores, "Quartz third restart reason");
    for flag in [None, Some("--json")] {
        let shown = super::output(home.command(&["why", play.talk]).args(flag));
        let text = answer(&shown, 0);
        for (n, marker) in [
            fact,
            option,
            first,
            last,
            restarted,
            old_values[1],
            "A=9 B=4 C=1 D=3",
        ]
        .into_iter()
        .enumerate()
        {
            let shown = text.contains(marker);
            assert!(shown, "Value {n} is not released.");
        }
        let tally = super::output(home.command(&["result", play.talk]).args(flag));
        assert!(answer(&tally, 0).contains(if flag.is_some() {
            "Last vote"
        } else {
            " seats voted."
        }));
    }
    run(
        &home,
        &[
            "rule",
            &format!("{}-o1", play.talk),
            "A",
            "--lead",
            play.lead,
        ],
        0,
    );
    play.log_lacks(&[
        fact,
        option,
        first,
        last,
        restarted,
        old_values[1],
        "A=2 B=9 C=1 D=3",
    ]);
}

fn open_format(home: &Home, format: &str) -> Value {
    let args = ["open", format, "How good is the plan?", "--seats", "3"];
    json(&super::output(home.command(&args).arg("--json")), 0)["data"].clone()
}

fn released(play: &Talk<'_>, command: &str, marks: &[&str]) {
    for flag in [None, Some("--json")] {
        let shown = super::output(play.home.command(&[command, play.talk]).args(flag));
        let text = answer(&shown, 0);
        for marker in marks {
            assert!(text.contains(marker), "{command} does not show {marker}.");
        }
    }
}

#[test]
fn a_forecast_keeps_its_numbers_sealed_until_release() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let opened = open_format(&home, "forecast");
    let play = Talk::new(&home, &opened);
    play.act(0, &["fact"], "The last plan had one fault.");
    play.pass(&[1, 2]);

    let marks = [
        "Quartz first number",
        "734821",
        "Quartz new number",
        "734822",
    ];
    let (_, old) = play.cast(0, &["number", marks[1]], marks[0]);
    play.inspect(&old, marks[0], Some(marks[1]));
    let new = play.act(0, &["number", marks[3]], marks[2]);
    play.inspect(&new, marks[2], Some(marks[3]));
    play.act(1, &["number", "5"], "");
    play.act(2, &["number", "6"], "");
    // The discussion is open, but the numbers of the first vote are not.
    play.inspect(&new, marks[2], Some(marks[3]));
    play.pass(&[0, 1, 2]);
    let last = ["Quartz last number", "734823"];
    let final_id = play.act(0, &["number", last[1]], last[0]);
    play.inspect(&final_id, last[0], Some(last[1]));
    play.act(1, &["number", "5"], "");
    let hidden = [&marks[..], &last].concat();
    for (args, exit) in play.open_views(&new) {
        both(&home, &args, exit, &hidden);
    }
    play.log_lacks(&hidden);
    play.act(2, &["number", "6"], "");
    released(&play, "why", &hidden[2..]);
    released(&play, "result", &[last[0], last[1]]);
}

#[test]
fn a_review_keeps_its_weights_sealed_until_release() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let opened = open_format(&home, "review");
    let play = Talk::new(&home, &opened);
    let finding = "Quartz page 2 has a fault";
    let id = play.act(0, &["finding"], finding);
    play.inspect(&id, finding, None);
    play.pass(&[1]);
    // The author sees the finding only now.
    assert!(run(&home, &["next", play.words[2]], 0).contains(finding));
    play.act(2, &["answer", "--to", &id], "Right.");
    let marks = ["Quartz weight reason", "A=7"];
    let ballot = play.act(0, &["score", marks[1]], marks[0]);
    play.inspect(&ballot, marks[0], Some(marks[1]));
    play.log_lacks(&marks);
    play.act(1, &["score", "A=4"], "");
    released(&play, "why", &marks);
    released(&play, "result", &["5.5", finding]);
}

#[test]
fn a_review_shows_no_one_before_the_release_that_a_vote_names_findings_as_the_same() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let opened = open_format(&home, "review");
    let play = Talk::new(&home, &opened);
    play.act(0, &["finding"], "Quartz page 2 has a fault");
    play.act(1, &["finding"], "Quartz page 3 has a fault");
    play.pass(&[2]);
    // The card of each reviewer asks for `--same A=C`, so the vote names another pair.
    let marks = ["Quartz same reason", ", same A=B"];
    let head = ["score", "A=7", "B=2", "--same", "A=B"];
    let ballot = play.act(0, &head, marks[0]);
    play.inspect(&ballot, marks[0], Some(marks[1]));
    for (args, exit) in play.open_views(&ballot) {
        both(&home, &args, exit, &["same", "joined"]);
    }
    play.log_lacks(&marks);
    play.act(1, &head, "");
    released(&play, "why", &marks);
    released(&play, "result", &["are the same"]);
}

#[cfg(debug_assertions)]
#[test]
fn a_follow_and_wait_start_while_ballots_are_sealed() {
    use crate::support::{Capture, Process, wait_until};
    use std::os::unix::net::UnixDatagram;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    fn event(socket: &UnixDatagram, name: &str) {
        let until = Instant::now() + Duration::from_secs(3);
        let mut bytes = [0; 64];
        for _ in 0..128 {
            let left = until.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "No {name} event.");
            socket
                .set_read_timeout(Some(left))
                .unwrap_or_else(|error| panic!("{error}"));
            let n = socket
                .recv(&mut bytes)
                .unwrap_or_else(|error| panic!("No {name} event: {error}"));
            if &bytes[..n] == name.as_bytes() {
                return;
            }
        }
        panic!("No {name} event.");
    }

    let home = Home::new();
    let path = home.path.with_file_name("events.sock");
    let events = UnixDatagram::bind(&path).unwrap_or_else(|error| panic!("{error}"));
    let _server = Process(
        home.command(&["serve", "--detached"])
            .env("HALL_TEST_EVENTS", &path)
            .stdin(Stdio::null())
            .spawn()
            .unwrap_or_else(|error| panic!("{error}")),
    );
    assert!(home.wait_for_answer());
    let opened = open(&home);
    let play = Talk::new(&home, &opened);
    play.act(0, &["fact"], "Read the meter.");
    play.pass(&[1, 2]);
    play.pass(&[0, 1, 2]);
    let marks = ["Quartz plain wait reason", "Quartz structured wait reason"];
    let scores = ["A=7 B=2 C=4", "A=3 B=8 C=6"];
    play.act(0, &["score", "A=7", "B=2", "C=4"], marks[0]);
    play.act(1, &["score", "A=3", "B=8", "C=6"], marks[1]);
    let watching = [None, Some("--json")].map(|flag| {
        let child = Capture::start(
            home.command(&["watch", "--follow", play.talk]).args(flag),
            Stdio::null(),
        );
        event(&events, "following");
        child
    });
    let waiting = [None, Some("--json")]
        .into_iter()
        .enumerate()
        .map(|(seat, flag)| {
            let child = Capture::start(
                home.command(&["next", play.words[seat], "--wait"])
                    .args(flag),
                Stdio::null(),
            );
            event(&events, "parked");
            child
        })
        .collect::<Vec<_>>();
    assert!(watching[1].peek_stdout(|bytes| bytes.is_empty()));
    play.act(
        2,
        &["score", "A=9", "B=1", "C=0"],
        "Quartz final first reason",
    );
    for (seat, child) in waiting.into_iter().enumerate() {
        let next = child.wait();
        for marker in [marks[1 - seat], scores[1 - seat]] {
            lacks(&raw(&next), marker, "next --wait");
        }
        assert!(answer(&next, 0).contains(": objections"));
        if seat == 1 {
            sealed_keys(&json(&next, 0));
        }
    }
    play.pass(&[0, 1, 2]);
    for seat in 0..3 {
        play.act(
            seat,
            &["score", "A=8", "B=3", "C=5"],
            "Quartz closing reason",
        );
    }
    let seen = |bytes: &[u8]| {
        bytes
            .windows(b"A ruling is due.".len())
            .any(|line| line == b"A ruling is due.")
    };
    assert!(wait_until(|| watching[0].peek_stdout(seen)));
    assert!(watching[1].peek_stdout(|bytes| bytes.is_empty()));
    run(
        &home,
        &[
            "rule",
            &format!("{}-o0", play.talk),
            "A",
            "--lead",
            play.lead,
        ],
        0,
    );
    let [plain, structured] = watching.map(Capture::wait);
    let (before, after) = answer(&plain, 0)
        .split_once("A ruling is due.")
        .unwrap_or_else(|| panic!("No release line."));
    assert!(before.contains("step 3"));
    assert!(after.contains("This talk ended: RULED."));
    assert!(string(&json(&structured, 0)["text"]).contains("This talk ended: RULED."));
    for marker in marks.into_iter().chain(scores) {
        lacks(before.as_bytes(), marker, "watch --follow");
        lacks(&raw(&structured), marker, "watch --follow --json");
    }
}

#[test]
fn a_stop_releases_votes_but_not_words() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let opened = open(&home);
    let play = Talk::new(&home, &opened);
    play.act(0, &["fact"], "Quartz stopped fact");
    play.pass(&[1, 2]);
    play.pass(&[0, 1, 2]);
    let reason = "Quartz interrupted vote reason";
    let ballot = play.act(0, &["score", "A=1", "B=9", "C=3"], reason);
    play.inspect(&ballot, reason, Some("A=1 B=9 C=3"));
    run(&home, &["stop", play.talk, "--lead", play.lead], 0);
    for flag in [None, Some("--json")] {
        let stopped = super::output(home.command(&["why", play.talk, &ballot]).args(flag));
        let answer = answer(&stopped, 0);
        assert!(answer.contains(reason));
        assert!(answer.contains("A=1 B=9 C=3"));
        assert!(!answer.contains(play.lead));
    }
    play.log_lacks(&[reason, "A=1 B=9 C=3"]);
}

/// The texts of a discussion, each with the index of its writer.
#[derive(Default)]
struct Discussion(Vec<(usize, String, &'static str)>);

impl Discussion {
    /// The seats of a group have indexes that are all even or all odd.
    fn check(&self, play: &Talk<'_>) {
        let marks: Vec<_> = self.0.iter().map(|(.., mark)| *mark).collect();
        let words = ["due", play.talk, "--words", "--lead", play.lead];
        // Only the lead gets the words of the seats.
        for flag in [None, Some("--json")] {
            let shown = super::output(play.home.command(&words).args(flag));
            assert_eq!(shown.status.code(), Some(0));
            marks
                .iter()
                .for_each(|mark| lacks(&raw(&shown), mark, "due"));
        }
        for (_, entry, _) in &self.0 {
            for (args, exit) in play.open_views(entry) {
                both(play.home, &args, exit, &marks);
            }
        }
        for (reader, word) in play.words.iter().enumerate() {
            let is_other = |writer: usize| writer % 2 != reader % 2;
            let texts = self.0.iter().filter(|(writer, ..)| is_other(*writer));
            let hidden: Vec<_> = texts.map(|(.., mark)| *mark).collect();
            for args in [&["join", word][..], &["next", word], &["read", word, "1"]] {
                both(play.home, args, 0, &hidden);
            }
            for (writer, entry, mark) in &self.0 {
                let exit = if is_other(*writer) { 2 } else { 0 };
                for text in both(play.home, &["read", word, entry], exit, &hidden) {
                    assert_eq!(text.contains(mark), !is_other(*writer));
                }
            }
        }
        play.log_lacks(&marks);
    }
}

fn due(play: &Talk<'_>) -> Vec<usize> {
    let due = json(&play.home.run(&["due", play.talk, "--json"]), 0);
    let seats = due["data"]["seats"].as_array().into_iter().flatten();
    seats
        .filter_map(Value::as_u64)
        .map(|n| n as usize - 1)
        .collect()
}

/// The first group gives A the most points, and the second one gives them to B.
fn vote_by_group(play: &Talk<'_>) {
    for seat in 0..6 {
        let points = if seat % 2 == 0 {
            ["A=8", "B=2", "C=1"]
        } else {
            ["A=1", "B=9", "C=3"]
        };
        play.act(seat, &[&["score"], &points[..]].concat(), "");
    }
}

fn open_grouped_decision(home: &Home) -> Value {
    let args = [
        "open",
        "decision",
        "Where should we keep the cache?",
        "--seats",
        "6",
        "--groups",
        "2",
        "--option",
        "Use one server.",
        "--option",
        "Use a local copy.",
        "--option",
        "Keep two copies.",
        "--ruling",
        "--json",
    ];
    json(&home.run(&args), 0)["data"].clone()
}

#[test]
fn a_collect_restart_refusal_names_the_commands_that_work() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let opened = open_grouped_decision(&home);
    let play = Talk::new(&home, &opened);
    for _ in 0..2 {
        play.pass(&[0, 1, 2, 3, 4, 5]);
    }
    vote_by_group(&play);
    let order = [
        "order",
        "Check the cost.",
        "--talk",
        play.talk,
        "--lead",
        play.lead,
    ];
    let expected = format!(
        "Not saved. The groups could read each other if this step starts again.\n\
         Run hall order \"TEXT\" --talk {}, or open a new talk.\n",
        play.talk,
    );
    let refusal = home.run(&[&order[..], &["--from", "options"]].concat());
    assert_eq!(answer(&refusal, 3), expected);
    let refusal = home.run(&[&order[..], &["--from", "options", "--json"]].concat());
    assert_eq!(json(&refusal, 3)["text"], expected);
    run(&home, &order, 0);
    let card = home.run(&["next", play.words[0]]);
    let shown = answer(&card, 0);
    assert!(shown.contains(": first vote"));
    assert!(shown.contains("Check the cost."));
}

#[test]
fn no_command_shows_a_discussion_outside_its_group_until_the_release() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let opened = open_grouped_decision(&home);
    let play = Talk::new(&home, &opened);
    let all = [0, 1, 2, 3, 4, 5];
    play.pass(&all);
    play.pass(&all);
    vote_by_group(&play);

    let mut texts = Discussion::default();
    for (writer, mark) in [(0, "Quartz objection one"), (1, "Quartz objection two")] {
        let entry = play.act(writer, &["objection", "--to", "A"], mark);
        texts.0.push((writer, entry, mark));
        texts.check(&play);
    }
    play.pass(&[2, 3, 4, 5]);
    let owners = due(&play);
    assert_eq!(owners.len(), 2);
    for (owner, mark) in owners
        .into_iter()
        .zip(["Quartz answer one", "Quartz answer two"])
    {
        let entry = texts.0[owner % 2].1.clone();
        let entry = play.act(owner, &["answer", "--to", &entry], mark);
        texts.0.push((owner, entry, mark));
    }
    // The last vote is due, and its cards show the discussion.
    texts.check(&play);
    vote_by_group(&play);

    let marks: Vec<_> = texts.0.iter().map(|(.., mark)| *mark).collect();
    let line = "Top of each group: A, B. The groups differ.";
    let groups = |could_read: bool| {
        let group = |n: u16, top: &str| serde_json::json!({"group": n, "ballots": 3, "top": [top], "discussed": true});
        serde_json::json!({
            "each": [group(1, "A"), group(2, "B")],
            "differ": true,
            "could_read_each_other": could_read,
        })
    };
    released(&play, "why", &marks);
    released(&play, "result", &[line]);
    let result = json(&home.run(&["result", play.talk, "--json"]), 0);
    assert_eq!(result["data"]["groups"], groups(false));

    // A vote that starts again hides the texts again, but the groups had time to read them.
    let order = [
        "order",
        "Look at the cost.",
        "--talk",
        play.talk,
        "--lead",
        play.lead,
    ];
    both(&home, &order, 0, &marks);
    texts.check(&play);
    vote_by_group(&play);
    let sentence = format!("{line} The groups could read each other before this vote.");
    released(&play, "result", &[&sentence]);
    let result = json(&home.run(&["result", play.talk, "--json"]), 0);
    assert_eq!(result["data"]["groups"], groups(true));
}
