//! Talks of the formats through the real commands. Each answer has the form that its card prints.

use std::hash::{DefaultHasher, Hash, Hasher};

use crate::support::make_dir;
use crate::{Home, Value, code, json, output, run, say};

const UNKNOWN: &str = "Unknown format. Run hall open again with one of these names: decision, review, devil, forecast, cause, debate, retro.\n";

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_else(|| panic!("Expected text."))
}

/// An open talk and the words of its seats.
struct Table<'a> {
    home: &'a Home,
    talk: String,
    lead: String,
    words: Vec<String>,
    opened: String,
}

impl<'a> Table<'a> {
    fn open(home: &'a Home, args: &[&str]) -> Self {
        let answer = json(&home.run(&[&["open", "--json"], args].concat()), 0);
        let data = &answer["data"];
        let seats = data["seats"].as_array().into_iter().flatten();
        Self {
            home,
            talk: string(&data["talk"]).to_owned(),
            lead: string(&data["lead"]).to_owned(),
            words: seats.map(|seat| string(&seat["word"]).to_owned()).collect(),
            opened: string(&answer["text"]).to_owned(),
        }
    }

    /// Send the form as it stands on the card, with a value for each NUMBER, the example for each
    /// ID, and a text for each empty line.
    fn fill(&self, seat: usize, values: &[&str], texts: &[&str]) {
        let card = run(self.home, &["next", &self.words[seat - 1]], 0);
        let missing = |what: &str| -> String { panic!("No {what} for s{seat}.\n{card}") };
        let form = card
            .split_once("\nRUN\nhall say ")
            .and_then(|(_, form)| form.split_once(" <<'"))
            .and_then(|(head, rest)| Some((head, rest.split_once("'\n")?)))
            .and_then(|(head, (end, rest))| Some((head, rest.split_once(&format!("\n{end}\n"))?)));
        let Some((head, (body, hint))) = form else {
            panic!("No form for s{seat}.\n{card}");
        };
        let mut values = values.iter();
        let mut texts = texts.iter();
        let mut ids = hint
            .split(", for example ")
            .skip(1)
            .filter_map(|rest| rest.split(['.', ' ']).next());
        let mut words = |line: &str| -> Vec<String> {
            line.split(' ')
                .map(|word| match (word, word.strip_suffix("NUMBER")) {
                    ("ID", _) => ids.next().map_or_else(|| missing("example"), str::to_owned),
                    (_, Some(start)) => {
                        let value = values.next();
                        format!(
                            "{start}{}",
                            value.map_or_else(|| missing("value"), |v| (*v).to_owned())
                        )
                    }
                    _ => word.to_owned(),
                })
                .collect()
        };
        let head = words(head);
        let mut lines = Vec::new();
        for line in body.lines() {
            let is_empty = line.starts_with("your ") && line.contains(", at most ");
            lines.push(if is_empty {
                texts
                    .next()
                    .map_or_else(|| missing("text"), |text| (*text).to_owned())
            } else {
                words(line).join(" ")
            });
        }
        assert!(values.next().is_none() && texts.next().is_none(), "{card}");
        let head: Vec<_> = head.iter().map(String::as_str).collect();
        let receipt = say(self.home, head[0], &head[1..], &lines.join("\n"), 0);
        assert!(receipt.starts_with("Saved"), "{receipt}");
    }

    fn pass(&self, seats: &[usize]) {
        for &seat in seats {
            let code = code(self.home, &self.words[seat - 1]);
            say(self.home, &code, &["pass"], "", 0);
        }
    }

    /// The present step, its round and the seats that owe an answer.
    fn due(&self) -> (u64, u64, Vec<u64>) {
        let due = json(&self.home.run(&["due", &self.talk, "--json"]), 0);
        let data = &due["data"];
        let seats = data["seats"].as_array().into_iter().flatten();
        let number = |value: &Value| value.as_u64().unwrap_or_default();
        let mut seats: Vec<_> = seats.map(number).collect();
        seats.sort_unstable();
        (number(&data["step"]), number(&data["lap"]), seats)
    }

    /// The answer has each of these parts, in this order.
    fn shows(&self, command: &str, parts: &[&str]) {
        self.has(command, &run(self.home, &[command, &self.talk], 0), parts);
    }

    /// The long result. The JSON always has it as its text.
    fn details(&self, parts: &[&str]) -> Value {
        let text = run(self.home, &["result", &self.talk, "--details"], 0);
        self.has("result", &text, parts);
        let result = json(&self.home.run(&["result", &self.talk, "--json"]), 0);
        assert!(result["text"] == text, "The JSON has another text.");
        result["data"].clone()
    }

    /// The commands that a result prints, in their order.
    fn commands(&self, text: &str) -> Vec<String> {
        let starts = ["Run hall ", "All texts: hall "];
        let commands = text.lines().flat_map(|line| {
            let rests = starts.iter().filter_map(|start| line.split_once(start));
            rests.map(|(_, rest)| rest.split_once(". ").map_or(rest, |(command, _)| command))
        });
        let name = |command: &str| command.trim_end_matches('.').replace(&self.talk, "TALK");
        commands.map(name).collect()
    }

    /// Run a command as the hall printed it. The lead word stands in for a terminal.
    fn obey(&self, command: &str) -> String {
        let command = command.replace("TALK", &self.talk);
        let mut args: Vec<_> = command
            .split(' ')
            .map(|word| word.trim_matches('"'))
            .collect();
        if matches!(args[0], "rule" | "order") {
            args.extend(["--lead", &self.lead]);
        }
        run(self.home, &args, 0)
    }

    fn has(&self, command: &str, text: &str, parts: &[&str]) {
        let mut rest = text;
        for part in parts {
            let found = rest.split_once(part);
            assert!(found.is_some(), "{command} does not show {part:?}.\n{text}");
            rest = found.map_or("", |(_, rest)| rest);
        }
    }
}

#[test]
fn a_review_runs_from_open_to_the_result() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let question = "Is the plan of the bridge ready?";
    let table = Table::open(&home, &["review", question, "--seats", "4"]);
    let end = format!(
        "\ns4 is the author.\nAt most 7 starts of agents and 1 h 15 min. A retry adds starts, and an order can add both.\nRun hall watch {}.\n",
        table.talk
    );
    assert!(table.opened.ends_with(&end), "{}", table.opened);
    assert_eq!(table.due(), (1, 1, vec![1, 2, 3]));
    table.fill(1, &[], &["Page 2 names no load."]);
    table.fill(2, &[], &["Page 5 names no person for the bolts."]);
    table.pass(&[3]);
    assert_eq!(table.due(), (2, 1, vec![4]));
    table.fill(4, &[], &["Right. I change it.", "Wrong. Page 6 has it."]);
    assert_eq!(table.due(), (3, 1, vec![1, 2, 3]));
    table.fill(1, &["9", "2"], &["It decides the beams."]);
    table.fill(2, &["6", "5"], &["Page 6 has only a team."]);
    table.fill(3, &["6", "2"], &["It is new to me."]);
    // A: 21 of 3 ballots. B: 9 of 3 ballots.
    table.shows(
        "result",
        &[
            "review ",
            ": ANSWERED. 3 of 3 seats voted.\nMARKS  ",
            question,
            "\n2 findings. The heaviest: A 7.0, B 3.0.\nA  e",
            "\nB  e",
            "\nOpen: each finding has an answer.\nRun hall result ",
            " --details.\n",
        ],
    );
    let data = table.details(&[
        "ANSWERED\n",
        "\nOpen findings: none.\n",
        "\nA              7.00\nB              3.00\nBallots           3\n",
        "\nFINDING A\ne",
        "\nFINDING B\ne",
        "\nRun hall why ",
    ]);
    // This format has no material, so it counts none.
    assert_eq!(data.get("facts_not_shown"), None);
    assert_eq!(data.get("lowest_text"), None);
    table.shows(
        "why",
        &[
            question,
            " s1 | Page 2 names no load.\n",
            " s2 | Page 5 names no person for the bolts.\n",
            " s4 | Right. I change it.\n",
            " s4 | Wrong. Page 6 has it.\n",
            "score: A=9 B=2\n",
            " s2 | Page 6 has only a team.\n",
        ],
    );
}

#[test]
fn a_review_vote_can_name_findings_as_the_same_and_a_wrong_form_saves_nothing() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let table = Table::open(&home, &["review", "Is the door safe?", "--seats", "4"]);
    table.fill(1, &[], &["The lock does not close."]);
    table.fill(2, &[], &["The door can not be locked."]);
    table.pass(&[3, 4]);
    let code = code(&home, &table.words[0]);
    let before = rows(&home);
    let wrong = "The part --same is not valid. Give two or more letters from your card with = between them, each letter one time, such as --same A=B or --same A=B,C=D.\n";
    for value in ["A", "A=C", "A=A", "A=B,B=A"] {
        let head = ["score", "A=8", "B=8", "--same", value];
        let refused = say(&home, &code, &head, "One lock.", 2);
        assert!(refused.starts_with(wrong), "{value}: {refused}");
    }
    assert!(before.is_ok_and(|before| rows(&home).is_ok_and(|after| before == after)));
    let head = ["score", "A=8", "B=8", "--same", "B=A"];
    let receipt = say(&home, &code, &head, "One lock.", 0);
    assert!(receipt.contains(": A=8 B=8, same A=B."), "{receipt}");
    let second = super::code(&home, &table.words[1]);
    let head = ["score", "A=8", "B=8", "--same", "A=B"];
    say(&home, &second, &head, "One lock.", 0);
    table.fill(3, &["8", "8"], &["One lock."]);
    // A vote with no group keeps the bytes of its row.
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let saved = rusqlite::Connection::open_with_flags(home.path.join("hall.db"), flags)
        .and_then(|db| {
            let sql = "SELECT group_concat(CAST(data AS TEXT), ' ') FROM entry WHERE CAST(data AS TEXT) LIKE '%Score%'";
            db.query_row(sql, [], |row| row.get::<_, String>(0))
        });
    let saved = saved.unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(saved.matches(r#""same":["A=B"]"#).count(), 2, "{saved}");
    assert_eq!(saved.matches("same").count(), 2, "{saved}");
    table.shows(
        "result",
        &[
            "\n1 finding, from 2 texts. The heaviest: A=B 8.0.\nA=B  e",
            " s1, s2 | ",
            "\nMore than half of the votes say that joined texts are the same.\n",
        ],
    );
    let data = table.details(&["\nA=B: 2 of 3 votes say that these are the same.\n"]);
    let expected =
        serde_json::json!([{"options":["A", "B"], "authors":[1, 2], "votes":2, "sum":24}]);
    assert_eq!(data.get("same"), Some(&expected));
}

#[test]
fn a_format_with_no_key_takes_no_same() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let question = ["decision", "Which door?", "--seats", "3"];
    let options = ["--option", "Oak", "--option", "Ash"];
    let table = Table::open(&home, &[question, options].concat());
    table.pass(&[1, 2, 3]);
    table.pass(&[1, 2, 3]);
    let code = code(&home, &table.words[0]);
    let head = ["score", "A=8", "B=8", "--same", "A=B"];
    let refused = say(&home, &code, &head, "One door.", 2);
    let text = "The part --same is not valid here. Leave it out.\n";
    assert!(refused.starts_with(text), "{refused}");
}

#[test]
fn a_forecast_runs_from_open_to_the_result() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let question = "How many days does the paint need?";
    let table = Table::open(&home, &["forecast", question, "--seats", "3"]);
    let line = "\nAt most 15 starts of agents and 55 min. A retry adds starts, and an order can add both.\nRun ";
    assert!(table.opened.contains(line), "{}", table.opened);
    assert!(!table.opened.contains(" is the "));
    table.fill(1, &[], &["The last wall took 6 days."]);
    table.pass(&[2]);
    table.fill(3, &[], &["Rain stops the work."]);
    table.fill(1, &["6"], &["It is the same wall."]);
    table.fill(2, &["9"], &["More rain comes."]);
    table.fill(3, &["21"], &["The wall is wet."]);
    table.fill(1, &[], &["The rain ended last week."]);
    table.pass(&[2]);
    table.fill(3, &[], &["That wall was smaller."]);
    assert_eq!(table.due(), (3, 2, vec![1, 3]));
    table.fill(1, &[], &["Right. It had half the size."]);
    table.fill(3, &[], &["The wall is still wet."]);
    table.fill(1, &["8"], &["Half the size is a fact."]);
    table.fill(2, &["9"], &["I see no change."]);
    table.fill(3, &["14"], &["It dries now."]);
    table.shows(
        "result",
        &[
            "forecast ",
            ": ANSWERED. 3 of 3 seats voted.\nMARKS  ",
            question,
            "\nMiddle number: 9. First vote: 9.\nAt least half of the numbers are from 8 to 14. All are from 8 to 14.\nLowest, 8  e",
            " s1 | Half the size is a fact.\nHighest, 14  e",
            " s3 | It dries now.\nOpen: ",
        ],
    );
    let data = table.details(&[
            "ANSWERED\n",
            "\nMiddle number of the last vote: 9.\n",
            "First vote: middle number 9. At least half of the numbers are from 6 to 21. All are from 6 to 21. Ballots: 3.\n",
            "Last vote: middle number 9. At least half of the numbers are from 8 to 14. All are from 8 to 14. Ballots: 3.\n",
            "\nLOWEST NUMBER, 8\n",
            " s1 | Half the size is a fact.\n",
            "\nHIGHEST NUMBER, 14\n",
            " s3 | It dries now.\n",
            "\nRun hall why ",
    ]);
    assert_eq!(data["facts_not_shown"], 0);
    assert!(data.get("groups").is_none());
    for (end, text) in [
        ("lowest_text", " s1 | Half the size is a fact."),
        ("highest_text", " s3 | It dries now."),
    ] {
        assert!(string(&data[end]).ends_with(text), "{data}");
    }
    table.shows(
        "why",
        &[
            "s1 changed its number: 6 (e",
            "s3 changed its number: 21 (e",
            question,
            " s3 | The wall is still wet.\n",
            "number: 14, because e",
        ],
    );
}

#[test]
fn a_debate_runs_from_open_to_the_result() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let question = "Where does the path go?";
    let positions = [
        "--option",
        "North of the lake",
        "--option",
        "South of the lake",
    ];
    let table = Table::open(
        &home,
        &[&["debate", question, "--seats", "4"][..], &positions].concat(),
    );
    let line = "\nAt most 20 starts of agents and 50 min. A retry adds starts, and an order can add both.\nRun ";
    assert!(table.opened.contains(line), "{}", table.opened);
    // The lot of the positions stays on the card of each seat.
    assert!(!table.opened.contains("position"));
    let first = [["7", "4"], ["3", "8"], ["6", "6"], ["5", "2"]];
    for (seat, values) in (1..).zip(&first) {
        table.fill(seat, values, &["It is my own view."]);
    }
    for seat in 1..=4 {
        table.fill(seat, &[], &["This bank has a road."]);
    }
    table.fill(1, &[], &["That bank floods."]);
    table.pass(&[2, 3, 4]);
    let (step, round, owes) = table.due();
    assert_eq!((step, round, owes.len()), (3, 2, 1));
    let author = usize::try_from(owes[0]).unwrap_or_default();
    table.fill(author, &[], &["Only in spring."]);
    let last = [["8", "5"], ["4", "9"], ["6", "8"], ["6", "8"]];
    for (seat, values) in (1..).zip(&last) {
        table.fill(seat, values, &["The road decides it."]);
    }
    // First: A 21 and B 20 of 4 ballots. Last: A 24 and B 30.
    table.shows(
        "result",
        &[
            "debate ",
            ": ANSWERED. 4 of 4 seats voted.\nMARKS  ",
            question,
            "\nBest: B, 7.5 of 10. 3 of 4 seats give no position more points. Then A 6.0. First vote: A 5.2, B 5.0.\nB  e3 lead | South of the lake\nAgainst: 1 seat prefers A. It says why:\ne",
            " s1 | The road decides it.\nOpen: no objection waits for an answer.\n",
        ],
    );
    table.details(&[
            "ANSWERED\n",
            "\nTop of the last vote: B. 3 of 4 ballots give no position more points than B.\nView against: 1 prefer A.\nOpen objections: none.\n",
            "\nB               5.00        7.50\nA               5.25        6.00\n",
            "\nPOSITION B\ne3 lead | South of the lake\n",
            "\nVIEW AGAINST, for A\n",
            " s1 | The road decides it.\n",
            "\nRun hall why ",
    ]);
    table.shows(
        "why",
        &[
            question,
            " | This bank has a road.\n",
            " s1 | That bank floods.\n",
            " | Only in spring.\n",
            "score: A=4 B=9\n",
        ],
    );
}

/// A decision that waits for a ruling. In its last vote A has 15, B has 21 and C has 18 of 3 ballots.
fn due_decision(home: &Home) -> Table<'_> {
    let question = "Which way does the path go?";
    let options = [
        "--option", "North", "--option", "South", "--option", "East", "--ruling",
    ];
    let args = [&["decision", question, "--seats", "3"][..], &options].concat();
    let decision = Table::open(home, &args);
    decision.fill(1, &[], &["The south way has a bridge."]);
    decision.pass(&[2, 3, 1, 2, 3]);
    let ballots = [["9", "7", "2"], ["2", "8", "7"], ["4", "6", "9"]];
    for _ in 0..2 {
        for (seat, points) in (1..).zip(&ballots) {
            decision.fill(seat, points, &["It is short."]);
        }
        if decision.due().0 == 4 {
            decision.pass(&[1, 2, 3]);
        }
    }
    decision
}

/// The number of values in the store, and a hash of all of them.
fn rows(home: &Home) -> rusqlite::Result<(usize, u64)> {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let db = rusqlite::Connection::open_with_flags(home.path.join("hall.db"), flags)?;
    let (mut count, mut hash) = (0, DefaultHasher::new());
    for table in ["talk", "entry", "body"] {
        let mut query = db.prepare(&format!("SELECT * FROM {table}"))?;
        let columns = query.column_count();
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            for column in 0..columns {
                format!("{:?}", row.get_ref(column)?).hash(&mut hash);
                count += 1;
            }
        }
    }
    Ok((count, hash.finish()))
}

#[test]
fn a_join_shows_one_more_count_and_saves_nothing() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let decision = due_decision(&home);
    let lines = " A retry adds starts, and an order can add both.\nThe ruling can take 72 h more.\nRun hall watch ";
    assert!(decision.opened.contains(lines), "{}", decision.opened);
    let before = rows(&home);
    assert!(before.as_ref().is_ok_and(|(count, _)| *count > 100));
    // A=C: 9 7 9.
    let above = "\
Joined for this view only. No vote changes. The saved result is below.
A=C: 8.3 together. Alone: C 6.0, A 5.0. 3 of 3 ballots give A and C numbers that differ by 3 or more. Perhaps they are not the same.
Count with the join: A=C 8.3, B 7.0.
At the top with the join: A=C. You can name A or C in the ruling. Then give the join as the reason. The command below uses the saved count.

";
    let details = "result TALK --details";
    for (command, next) in [
        ("result TALK", &[details, "rule TALK-o0 B"][..]),
        (details, &["rule TALK-o0 B"]),
    ] {
        let joined = decision.obey(&format!("{command} --same A=C"));
        assert_eq!(joined.strip_prefix(above), Some(&*decision.obey(command)));
        assert_eq!(decision.commands(&joined), next);
    }
    let answer = |more: &[&str]| {
        let args = [&["result", &decision.talk, "--json"], more].concat();
        json(&home.run(&args), 0)["data"].clone()
    };
    let (saved, mut joined) = (answer(&[]), answer(&["--same", "A=C"]));
    let lines = joined
        .as_object_mut()
        .and_then(|data| data.remove("joined"));
    let expected = serde_json::json!([
        {"options":["A", "C"], "sum":25, "apart":3},
        {"options":["B"], "sum":21, "apart":0},
    ]);
    assert_eq!(lines, Some(expected));
    assert!(saved == joined, "A saved field changed.");

    let refused = run(&home, &["result", &decision.talk, "--same", "A=D"], 2);
    let start = "This talk has no option D. Run hall ";
    let next = refused
        .strip_prefix(start)
        .and_then(|rest| rest.split_once(" to see each letter.\n"));
    assert_eq!(
        next.map(|(next, _)| next.replace(&decision.talk, "TALK")),
        Some(details.into())
    );
    assert!(before == rows(&home), "A row changed.");
}

#[test]
fn each_command_that_a_result_prints_works() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let details = "result TALK --details";

    let review = Table::open(&home, &["review", "Is the door safe?", "--seats", "3"]);
    review.pass(&[1, 2]);
    assert_eq!(review.commands(&review.obey("result TALK")), [details]);
    assert_eq!(review.commands(&review.obey(details)), ["why TALK"]);
    assert!(review.obey("why TALK").starts_with("0 findings.\n"));

    let forecast = Table::open(
        &home,
        &["forecast", "How long is the wall?", "--seats", "3"],
    );
    forecast.pass(&[1, 2, 3, 1, 2, 3]);
    let order = "order \"TEXT\" --talk TALK --from first_vote";
    let short = forecast.obey("result TALK");
    assert!(short.contains(": TOO_FEW.\n"), "{short}");
    assert_eq!(forecast.commands(&short), [details, order]);
    assert_eq!(forecast.commands(&forecast.obey(details)), [order]);
    forecast.obey(order);
    assert_eq!(forecast.due(), (2, 1, vec![1, 2, 3]));

    let decision = due_decision(&home);
    let short = decision.obey("result TALK");
    assert_eq!(decision.commands(&short), [details, "rule TALK-o0 B"]);
    let long = decision.obey(details);
    assert_eq!(decision.commands(&long), ["rule TALK-o0 B"]);
    decision.obey("rule TALK-o0 B");
    let short = decision.obey("result TALK");
    assert!(short.contains(": RULED B. "), "{short}");
    assert_eq!(decision.commands(&short), [details]);
}

#[test]
fn open_refuses_wrong_numbers_with_one_reason_and_saves_nothing() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let options = |count: usize| ["--option", "One more way."].repeat(count);
    let two = ["--option", "North", "--option", "South"];
    let three = [&two[..], &["--option", "East"]].concat();
    for (format, seats, more, reason) in [
        (
            "review",
            "2",
            vec![],
            "This format takes 3 to 14 seats. Run hall open again with a number from 3 to 14 after --seats.",
        ),
        (
            "debate",
            "13",
            two.to_vec(),
            "This format takes 4 to 12 seats. Run hall open again with a number from 4 to 12 after --seats.",
        ),
        (
            "review",
            "4",
            two.to_vec(),
            "This format takes no options. Run hall open again without --option.",
        ),
        (
            "forecast",
            "3",
            vec!["--ruling"],
            "This format has no ruling. Run hall open again without --ruling.",
        ),
        (
            "debate",
            "4",
            vec!["--option", "North"],
            "This format needs at least 2 different options. Run hall open again with one --option for each.",
        ),
        (
            "debate",
            "4",
            three,
            "With 4 seats, this format takes at most 2 options. Run hall open again with fewer.",
        ),
        (
            "decision",
            "3",
            options(13),
            "With 3 seats, this format takes at most 12 options. Run hall open again with fewer.",
        ),
        (
            "cause",
            "3",
            vec!["--width", "51"],
            "The width is a number from 1 to 50. Run hall open again with such a number after --width.",
        ),
        (
            "review",
            "9",
            vec!["--groups", "3"],
            "This format takes no groups. Run hall open again without --groups.",
        ),
        (
            "forecast",
            "8",
            vec!["--groups", "3"],
            "A talk has 1 to 3 groups, with at least 3 seats in each. Run hall open again with other numbers after --seats and --groups.",
        ),
    ] {
        let args = [&["open", format, "Which way?", "--seats", seats], &more[..]].concat();
        assert_eq!(run(&home, &args, 2), format!("{reason}\n"), "{format}");
    }
    assert_eq!(
        run(&home, &["watch"], 0),
        "No open talks. Run hall format.\n"
    );
}

#[test]
fn format_lists_each_format_and_touches_nothing() {
    const LIST: &str = "\
decision, 3 to 500 seats: Choose one option. Keep the reasons and the view against it.
review, 3 to 14 seats: Find what is wrong with a work. The author answers. The reviewers say how heavy each finding is.
devil, 3 to 14 seats: Try to break one proposal before it costs something. The owner answers each attack.
forecast, 3 to 500 seats: Estimate one number. Keep the spread, and the reasons for the lowest and the highest number.
cause, 3 to 50 seats: Find the most likely cause of a failure, and the test that can show it wrong.
debate, 4 to 12 seats: Give each position a defender. Then see which position is the strongest. Write each position after --option.
retro, 3 to 20 seats: Look back on finished work. Choose the changes for the next time.
Run hall open NAME QUESTION --seats N.
";
    let home = Home::new();
    assert_eq!(run(&home, &["format"], 0), LIST);
    assert!(!home.path.exists());
    make_dir(&home.path, 0o700);
    assert_eq!(json(&home.run(&["format", "--json"]), 0)["text"], LIST);
    assert!(std::fs::read_dir(&home.path).is_ok_and(|mut files| files.next().is_none()));
    // The other commands need a hall folder, and an empty name is none.
    let bare = |name: &str| output(home.command(&[name]).env("HALL_HOME", ""));
    assert_eq!(bare("format").status.code(), Some(0));
    assert_eq!(bare("watch").status.code(), Some(5));
    assert_eq!(
        run(&home, &["format", "review"], 2),
        "Too many arguments.\nUse: hall format\n"
    );
}

#[test]
fn open_takes_no_unknown_name_and_no_file() {
    let home = Home::new();
    let _stop = home.stop_on_drop();
    let file = home.path.with_file_name("own.toml");
    let source = include_str!("../../../hall-core/formats/review.toml");
    std::fs::write(&file, source).unwrap_or_else(|error| panic!("{error}"));
    let path = file.to_str().unwrap_or_default();
    for name in ["plan", "Review", "review.toml", path, source, ""] {
        let args = ["open", name, "Which way?", "--seats", "4"];
        assert_eq!(run(&home, &args, 2), UNKNOWN);
    }
    assert_eq!(
        run(&home, &["watch"], 0),
        "No open talks. Run hall format.\n"
    );
}
