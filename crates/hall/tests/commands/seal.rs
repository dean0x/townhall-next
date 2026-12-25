use std::collections::BTreeSet;
use std::fs;
use std::process::Output;

use crate::{Home, Value, answer, code, json, open, run, say};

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
    "next",
    "ready",
    "outcome",
    "first",
    "last",
    "ruling_reason",
    "against_text",
    "open_objections",
    "facts_not_shown",
];
const EMPTY: &[&str] = &["first", "last", "outcome", "against_text", "ruling_reason"];

fn sealed_keys(value: &Value) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                assert!(KEYS.contains(&key.as_str()), "Unexpected key: {key}");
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
    assert!(
        !bytes
            .windows(marker.len())
            .any(|window| window == marker.as_bytes()),
        "{command} shows a sealed value: {marker}"
    );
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
        .unwrap_or_else(|| panic!("No entry ID in: {receipt}"))
}

fn string(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("Expected text: {value}"))
}

struct Talk<'a> {
    home: &'a Home,
    talk: &'a str,
    lead: &'a str,
    words: [&'a str; 3],
}

impl<'a> Talk<'a> {
    fn new(home: &'a Home, opened: &'a Value) -> Self {
        Self {
            home,
            talk: string(&opened["talk"]),
            lead: string(&opened["lead"]),
            words: [0, 1, 2].map(|index| string(&opened["seats"][index]["word"])),
        }
    }

    fn act(&self, seat: usize, head: &[&str], body: &str) -> String {
        let receipt = say(self.home, &code(self.home, self.words[seat]), head, body, 0);
        id(&receipt).to_owned()
    }

    fn pass(&self, seats: &[usize]) {
        for &seat in seats {
            self.act(seat, &["pass"], "");
        }
    }

    fn inspect(&self, entry: &str, marker: &str, score: Option<&str>) {
        let mut hidden = vec![marker];
        hidden.extend(score);
        for (i, word) in self.words[..2].iter().enumerate() {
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

    fn open_views<'b>(&'b self, entry: &'b str) -> [(Vec<&'b str>, i32); 5] {
        [
            (vec!["due", self.talk], 0),
            (vec!["watch", self.talk], 0),
            (vec!["result", self.talk], 3),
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

    fn refusals(&self, used: &str, entry: &str, marker: &str) {
        let t = self.talk;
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
            (vec!["serve"], 0),
            (vec!["serve", "--stop"], 5),
            (vec!["run", t, "--lead", self.lead], 2),
            (vec!["verify", t], 0),
            (vec!["due", t, "--words"], 5),
            (vec!["order", "Change the brief.", "--talk", t], 5),
            (vec!["stop", t], 5),
            (
                vec!["rule", &format!("{t}-o0"), "A", "--lead", self.lead],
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
            (vec!["say", used, "pass"], 0),
            (
                vec![
                    "say",
                    &code(self.home, self.words[1]),
                    "score",
                    "A=5",
                    "B=3",
                    "C=6",
                    "--because",
                    entry,
                ],
                2,
            ),
            (vec!["say", &code(self.home, self.words[1]), "wrong"], 2),
        ] {
            if args[0] == "say" && args[1] == used {
                // The used act code belongs to the writer of the sealed text.
                both(self.home, &args, exit, &[]);
            } else {
                both(self.home, &args, exit, &[marker]);
            }
        }
    }

    fn log_lacks(&self, marks: &[&str]) {
        let log =
            fs::read(self.home.path.join("serve.log")).unwrap_or_else(|error| panic!("{error}"));
        for marker in marks.iter().copied().chain(self.words).chain([self.lead]) {
            lacks(&log, marker, "serve.log");
        }
    }
}

fn stable(mut bytes: String) -> String {
    // Only the random here-document word changes on each card.
    if let Some((_, tail)) = bytes.split_once("<<'")
        && let Some((end, _)) = tail.split_once('\'')
    {
        bytes = bytes.replace(end, "ENDWORD");
    }
    bytes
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
            "due", "help", "join", "next", "open", "order", "read", "result", "rule", "run", "say",
            "serve", "stop", "verify", "watch", "why",
        ])
    );

    let fact = "Quartz first meter point";
    let fact_id = play.act(0, &["fact"], fact);
    play.inspect(&fact_id, fact, None);
    play.pass(&[1, 2]);
    let option = "Quartz extra cache option";
    let option_id = play.act(0, &["option"], option);
    play.inspect(&option_id, option, None);
    play.pass(&[1, 2]);

    let first = "Quartz shared first reason";
    let scores = ["score", "A=2", "B=9", "C=1", "D=3"];
    let used = code(&home, play.words[0]);
    let old = id(&say(&home, &used, &scores, first, 0)).to_owned();
    play.inspect(&old, first, Some("A=2 B=9 C=1 D=3"));
    play.refusals(&used, &old, first);
    play.act(1, &["score", "A=4", "B=2", "C=8", "D=3"], first);
    let before = play.other_views(&old);
    let new = play.act(0, &["score", "A=9", "B=4", "C=1", "D=3"], first);
    assert_eq!(before, play.other_views(&old));
    assert!(run(&home, &["read", play.words[0], &new], 0).contains("A=9 B=4 C=1 D=3"));
    play.act(2, &scores, "Quartz last seat first reason");
    play.pass(&[0, 1, 2]);

    let last = "Quartz last vote reason";
    let last_id = play.act(0, &scores, last);
    play.inspect(&last_id, last, Some("A=2 B=9 C=1 D=3"));
    let stale = code(&home, play.words[0]);
    play.act(1, &scores, "Quartz second last reason");
    play.act(2, &scores, "Quartz third last reason");
    for args in [["why", play.talk], ["result", play.talk]] {
        let plain = run(&home, &args, 0);
        let structured = json(&home.run(&[args[0], args[1], "--json"]), 0);
        assert!(plain.contains("Last vote"));
        assert!(structured["text"].as_str().unwrap().contains("Last vote"));
    }
    let history = run(&home, &["why", play.talk], 0);
    for marker in [
        fact,
        option,
        first,
        last,
        "A=2 B=9 C=1 D=3",
        "A=9 B=4 C=1 D=3",
    ] {
        assert!(history.contains(marker), "No release for: {marker}");
    }
    play.log_lacks(&[
        fact,
        option,
        first,
        last,
        "A=2 B=9 C=1 D=3",
        "A=9 B=4 C=1 D=3",
    ]);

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
    both(&home, &["say", &stale, "pass"], 4, &[first, last]);
    let restarted = "Quartz restarted vote reason";
    let restarted_id = play.act(0, &scores, restarted);
    play.inspect(&restarted_id, restarted, Some("A=2 B=9 C=1 D=3"));
    play.act(1, &scores, "Quartz second restart reason");
    play.act(2, &scores, "Quartz third restart reason");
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
    for args in [
        ["watch", "--follow", play.talk],
        ["next", "--wait", play.words[1]],
    ] {
        for flag in [None, Some("--json")] {
            let output = super::output(home.command(&args).args(flag));
            answer(&output, 0);
        }
    }
    let released = home.run(&["why", play.talk, "--json"]);
    let bytes = raw(&released);
    for marker in [first, last, restarted] {
        assert!(
            bytes
                .windows(marker.len())
                .any(|window| window == marker.as_bytes())
        );
    }
    play.log_lacks(&[fact, option, first, last, restarted, "A=2 B=9 C=1 D=3"]);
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
