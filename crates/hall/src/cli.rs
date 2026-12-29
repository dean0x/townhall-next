//! Parse one command and send it through the local client.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, IsTerminal, Read, Write};
use std::process::ExitCode;

use hall_core::entry::{EntryNo, SeatId, TalkId};
use hall_core::format::Format;
use hall_core::integrity::forms;
use hall_core::text::{self, Field, Join, OptionId};

use crate::host::{Error, Home};
use crate::run::{self, Options};
use crate::seat::{Program, is_model};
use crate::wire::{Command, LINE_CAP, ReadItem, Request, Response, Source};
use crate::{client, door, serve};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Name {
    Join,
    Next,
    Read,
    Say,
    Ask,
    Open,
    Format,
    Order,
    Rule,
    Stop,
    Silent,
    Run,
    Due,
    Watch,
    Result,
    Why,
    Serve,
    Verify,
    Help,
}

#[derive(Clone, Copy)]
enum Flag {
    Switch,
    Value,
    Repeat,
    /// One value that can have spaces around its commas.
    List,
}

use Flag::{List, Repeat, Switch, Value};

struct Spec {
    name: Name,
    word: &'static str,
    form: &'static str,
    flags: &'static [(&'static str, Flag)],
}

impl Spec {
    const fn new(
        name: Name,
        word: &'static str,
        form: &'static str,
        flags: &'static [(&'static str, Flag)],
    ) -> Self {
        Self {
            name,
            word,
            form,
            flags,
        }
    }

    fn wrong(&self, message: &str) -> Response {
        Response::text(
            2,
            format!("{message}\nUse: hall {} {}", self.word, self.form)
                .trim_end()
                .to_owned(),
        )
    }
}

const SPECS: &[Spec] = &[
    Spec::new(
        Name::Join,
        "join",
        "<seat-word> [--family <name>]",
        &[("--family", Value)],
    ),
    Spec::new(
        Name::Next,
        "next",
        "<seat-word> [--wait]",
        &[("--wait", Switch)],
    ),
    Spec::new(Name::Read, "read", "<seat-word> <page-or-entry>", &[]),
    Spec::new(
        Name::Say,
        "say",
        "<act-code> <kind> [A=5 B=8] [--to <id>] [--because <id,id>] [--same <A=C>]",
        &[("--to", Value), ("--because", List), ("--same", List)],
    ),
    Spec::new(
        Name::Ask,
        "ask",
        "<question-or-> [--dir <path>] [--option <text>] [--format <name>] [--claude <model=n>] [--codex <model=n>] [--starts <n>] [--details] [--no-codex] [--lead <word>]",
        &[
            ("--dir", Value),
            ("--option", Repeat),
            ("--format", Value),
            ("--claude", Repeat),
            ("--codex", Repeat),
            ("--starts", Value),
            ("--details", Switch),
            ("--no-codex", Switch),
            ("--lead", Value),
        ],
    ),
    Spec::new(
        Name::Open,
        "open",
        "<format> <question> --seats <n> [--option <text>] [--width <n>] [--groups <n>] [--ruling] [--stay] [--family <name=n>] [--again]",
        &[
            ("--seats", Value),
            ("--option", Repeat),
            ("--width", Value),
            ("--groups", Value),
            ("--ruling", Switch),
            ("--stay", Switch),
            ("--family", Repeat),
            ("--again", Switch),
        ],
    ),
    Spec::new(Name::Format, "format", "", &[]),
    Spec::new(
        Name::Order,
        "order",
        "<text> --talk <id> [--from <step>] [--retire <id>] [--lead <word>]",
        &[
            ("--talk", Value),
            ("--from", Value),
            ("--retire", Value),
            ("--lead", Value),
        ],
    ),
    Spec::new(
        Name::Rule,
        "rule",
        "<talk>-o<n> <option-or-none> [--reason <text>] [--lead <word>]",
        &[("--reason", Value), ("--lead", Value)],
    ),
    Spec::new(
        Name::Stop,
        "stop",
        "<talk> [--reason <text>] [--lead <word>]",
        &[("--reason", Value), ("--lead", Value)],
    ),
    Spec::new(
        Name::Silent,
        "silent",
        "<talk> <seat> [--lead <word>]",
        &[("--lead", Value)],
    ),
    Spec::new(
        Name::Run,
        "run",
        "<talk> [--claude <model=n>] [--codex <model=n>] [--no-codex] [--dir <path>] [--width <n>] [--retries <n>] [--starts <n>] [--details] [--lead <word>]",
        &[
            ("--claude", Repeat),
            ("--codex", Repeat),
            ("--no-codex", Switch),
            ("--dir", Value),
            ("--width", Value),
            ("--retries", Value),
            ("--starts", Value),
            ("--details", Switch),
            ("--lead", Value),
        ],
    ),
    Spec::new(
        Name::Due,
        "due",
        "<talk> [--words --lead <word>]",
        &[("--words", Switch), ("--lead", Value)],
    ),
    Spec::new(
        Name::Watch,
        "watch",
        "[<talk>] [--follow]",
        &[("--follow", Switch)],
    ),
    Spec::new(
        Name::Result,
        "result",
        "<talk> [--details] [--same <C=D>]",
        &[("--details", Switch), ("--same", Repeat)],
    ),
    Spec::new(Name::Why, "why", "<talk> [<entry>]", &[]),
    Spec::new(Name::Serve, "serve", "[--stop]", &[("--stop", Switch)]),
    Spec::new(Name::Verify, "verify", "[<talk>]", &[]),
    Spec::new(Name::Help, "help", "", &[]),
];

fn help() -> String {
    let mut lines = vec![
        r#"hall ask "Question?""#.into(),
        "5 agents of Claude Code answer your question together, vote, and give one result. If only Codex is ready, Codex answers.".into(),
        r#"More: --dir . (let them read this folder), --option "TEXT" (your own choice), --format NAME, --starts N (a limit)."#.into(),
        "Report a fault: https://github.com/dean0x/townhall/issues".into(),
        String::new(),
        "Seat commands:".into(),
    ];
    for spec in SPECS {
        if spec.name == Name::Ask {
            lines.push("Other commands:".into());
        }
        lines.push(
            format!("  hall {} {}", spec.word, spec.form)
                .trim_end()
                .to_owned(),
        );
    }
    lines.push("A pass takes no reason.".into());
    lines.push(
        "hall result shows a result to read in one minute. Add --details for all points and full texts. hall why shows each entry."
            .into(),
    );
    lines.push(
        "Add --groups 2 or --groups 3 to hall open for blind groups. The result shows the top option or the middle number of each group."
            .into(),
    );
    lines.push(
        "Add --same C=D to read two options as one. No vote changes, and nothing is saved.".into(),
    );
    lines.push(
        "With hall run, --details lists each seat in the plan. It shows all faults and each saved, refused or late answer."
            .into(),
    );
    lines.push("Add --json for one JSON answer.".into());
    lines.join("\n")
}

/// The built-in formats. The program knows them, so no process and no file is necessary.
fn formats() -> Result<String, String> {
    let mut text = String::new();
    for name in Format::names() {
        let format = Format::builtin(name).map_err(|error| error.to_string())?;
        let (low, high) = format.seat_range();
        text.push_str(&format!(
            "{name}, {low} to {high} seats: {}\n",
            format.purpose()
        ));
    }
    text.push_str("Run hall open NAME QUESTION --seats N.\n");
    Ok(text)
}

/// What one command line asks for.
enum Action {
    /// The program knows the answer itself.
    Print(String),
    Send(Command),
    /// The client itself carries the talk. It makes many calls.
    Carry(Options),
    Ask(run::ask::Ask),
}

pub fn run(args: &[OsString]) -> ExitCode {
    let stdin = io::stdin();
    let (action, json) = parse(args, &mut stdin.lock(), stdin.is_terminal());
    let response = match action {
        Ok(Action::Send(call)) => execute(call, json),
        Ok(Action::Carry(options)) => carry(options, json),
        Ok(Action::Ask(options)) => ask(options, json),
        Ok(Action::Print(text)) => Response::text(0, text),
        Err(error) => error,
    };
    let exit = response.exit;
    drop(emit(&response, json));
    ExitCode::from(exit)
}

pub fn detached() -> ExitCode {
    match Home::discover().and_then(|home| serve::run(&home)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            drop(emit(&offline(error), false));
            ExitCode::from(5)
        }
    }
}

fn offline(error: Error) -> Response {
    Response::text(5, error.to_string())
}

fn for_person(source: Source, stdout_terminal: bool, json: bool, details: bool) -> bool {
    matches!(source, Source::Terminal) && stdout_terminal && !json && !details
}

fn result_view(mut call: Command, source: Source, stdout_terminal: bool) -> Command {
    if let Command::Result {
        json,
        details,
        same,
        person,
        ..
    } = &mut call
    {
        *person = for_person(source, stdout_terminal, *json, *details) && same.is_empty();
    }
    call
}

fn execute(call: Command, json: bool) -> Response {
    let source = door::source();
    let call = result_view(call, source, io::stdout().is_terminal());
    match Home::discover() {
        Ok(home) if matches!(call, Command::Serve {}) => match serve::open(&home) {
            Ok(text) => Response::text(0, text),
            Err(error) => offline(error),
        },
        Ok(home) => client::call(&home, Request { door: source, call }, |view| {
            if json { Ok(()) } else { emit(view, false) }
        }),
        Err(error) => offline(error),
    }
}

fn carry(options: Options, json: bool) -> Response {
    match Home::discover() {
        Ok(home) => run::run(&home, door::source(), options, &mut |line| {
            // A closed output does not end the agents.
            if !json {
                drop(emit(&Response::text(0, line), false));
            }
        }),
        Err(error) => offline(error),
    }
}

fn ask(options: run::ask::Ask, json: bool) -> Response {
    let source = door::source();
    let stdout_terminal = io::stdout().is_terminal();
    let person = for_person(source, stdout_terminal, json, options.details);
    // The details are for a person too, so they do not hide a choice of the hall.
    let seen = for_person(source, stdout_terminal, json, false);
    run::ask::run(source, options, person, seen, &mut |line| {
        if !json {
            drop(emit(&Response::text(0, line), false));
        }
    })
}

fn emit(response: &Response, json: bool) -> io::Result<()> {
    if response.exit == 0 {
        write(&mut io::stdout().lock(), response, json)
    } else {
        write(&mut io::stderr().lock(), response, json)
    }
}

fn write(out: &mut impl Write, response: &Response, json: bool) -> io::Result<()> {
    fn line(out: &mut impl Write, text: &str) -> io::Result<()> {
        out.write_all(text.as_bytes())?;
        if !text.ends_with('\n') {
            out.write_all(b"\n")?;
        }
        out.flush()
    }
    if json {
        let text = serde_json::to_string(response)?;
        line(out, &text)
    } else if !response.text.is_empty() {
        line(out, &response.text)
    } else {
        Ok(())
    }
}

fn parse(
    args: &[OsString],
    input: &mut impl Read,
    terminal: bool,
) -> (Result<Action, Response>, bool) {
    let mut words = args.iter().map(|arg| arg.to_str());
    let mut json = false;
    let mut command = words.next();
    if command == Some(Some("--json")) {
        json = true;
        command = words.next();
    }
    let Some(command) = command else {
        return (Ok(Action::Print(help())), json);
    };
    match (command, words.len()) {
        (Some("--help" | "-h"), 0) => return (Ok(Action::Print(help())), json),
        (Some("--version" | "-V"), 0) => {
            let version = concat!("hall ", env!("CARGO_PKG_VERSION"));
            return (Ok(Action::Print(version.into())), json);
        }
        _ => (),
    }
    let selected = command.and_then(|word| SPECS.iter().find(|spec| spec.word == word));
    let fallback_json = words
        .clone()
        .take_while(|word| *word != Some("--"))
        .any(|word| word == Some("--json"));
    let result = match (selected, command) {
        (Some(spec), _) => fields(spec, words, &mut json).and_then(|args| {
            let value = build(spec.name, &args, json, input, terminal);
            value.map_err(|error| spec.wrong(&error))
        }),
        (None, Some(word)) => Err(Response::text(
            2,
            format!("Unknown command{}.\nUse: hall help", label(word)),
        )),
        (None, None) => Err(Response::text(
            2,
            "The command is not UTF-8.\nUse: hall help",
        )),
    };
    let json = json || (result.is_err() && fallback_json);
    (result, json)
}

// A name is useful in a diagnostic, but a whole argument can contain text.
pub fn label(word: &str) -> String {
    let has_word = forms(&word.to_ascii_lowercase()).next().is_some();
    if has_word || text::check_secrets([(Field::AnswerHead, word)]).is_err() {
        return String::new();
    }
    const MAX: usize = 32;
    let short: String = word.chars().take(MAX).collect();
    let suffix = if short.len() < word.len() { "..." } else { "" };
    format!(" '{}{suffix}'", text::escape(&short))
}

#[derive(Default)]
struct Args<'a> {
    positions: Vec<&'a str>,
    flags: BTreeMap<&'a str, Vec<&'a str>>,
}

fn fields<'a>(
    spec: &Spec,
    words: impl Iterator<Item = Option<&'a str>>,
    json: &mut bool,
) -> Result<Args<'a>, Response> {
    let mut words = words.peekable();
    let mut args = Args::default();
    let mut flags = true;
    while let Some(word) = words.next() {
        let word = word.ok_or_else(|| spec.wrong("An argument is not UTF-8."))?;
        if !flags || !word.starts_with('-') || word == "-" {
            args.positions.push(word);
            continue;
        }
        match word {
            "--" => {
                flags = false;
                continue;
            }
            "--json" if !*json => {
                *json = true;
                continue;
            }
            "--json" => return Err(spec.wrong("Use --json only once.")),
            _ => (),
        }
        let (_, kind) = spec
            .flags
            .iter()
            .find(|(flag, _)| *flag == word)
            .ok_or_else(|| {
                if spec.name == Name::Ask {
                    spec.wrong("Unknown flag.")
                } else {
                    let name = word.split_once('=').map_or(word, |(name, _)| name);
                    spec.wrong(&format!("Unknown flag{}.", label(name)))
                }
            })?;
        let found = args.flags.entry(word).or_default();
        if !found.is_empty() && !matches!(kind, Repeat) {
            return Err(spec.wrong(&format!("Use {word} only once.")));
        }
        let value = match kind {
            Switch => "",
            Value | Repeat | List => words
                .next()
                .flatten()
                .filter(|arg| *arg != "--")
                .ok_or_else(|| spec.wrong(&format!("Give a UTF-8 value for {word}.")))?,
        };
        found.push(value);
        if matches!(kind, List) {
            let mut last = value;
            while let Some(more) =
                words.next_if(|word| word.is_some_and(|word| text::goes_on(last, word)))
            {
                last = more.unwrap_or_default();
                found.push(last);
            }
        }
    }
    Ok(args)
}

impl<'a> Args<'a> {
    fn value(&self, flag: &str) -> Option<&'a str> {
        self.flags
            .get(flag)
            .and_then(|values| values.first().copied())
    }

    fn values(&self, flag: &str) -> impl Iterator<Item = &'a str> + '_ {
        self.flags.get(flag).into_iter().flatten().copied()
    }

    fn string(&self, flag: &str) -> Option<String> {
        self.value(flag).map(str::to_owned)
    }

    fn has(&self, flag: &str) -> bool {
        self.flags.contains_key(flag)
    }

    fn number(&self, flag: &str) -> Result<Option<u16>, String> {
        self.value(flag)
            .map(|value| digits(value).ok_or_else(|| format!("Give a number for {flag}.")))
            .transpose()
    }

    fn position(&self, n: usize, name: &str) -> Result<&'a str, String> {
        self.positions
            .get(n)
            .copied()
            .ok_or_else(|| format!("Give the {name}."))
    }

    fn talk(&self, n: usize) -> Result<String, String> {
        talk(self.position(n, "talk id")?)
    }

    fn optional_talk(&self) -> Result<Option<String>, String> {
        self.positions.first().map(|id| talk(id)).transpose()
    }
}

fn digits<N: std::str::FromStr>(value: &str) -> Option<N> {
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

fn talk(id: &str) -> Result<String, String> {
    TalkId::parse(id)
        .map(|_| id.to_owned())
        .ok_or_else(|| "Invalid talk id.".into())
}

fn entry(value: &str) -> Option<EntryNo> {
    EntryNo::new(digits(value.strip_prefix('e')?)?)
}

fn pairs<'a>(
    values: impl Iterator<Item = &'a str>,
    flag: &str,
) -> Result<Vec<(String, u16)>, String> {
    values
        .map(|value| {
            let error = || format!("Give a name and number for {flag}, with = between them.");
            let (name, count) = value
                .rsplit_once('=')
                .filter(|(name, _)| !name.is_empty())
                .ok_or_else(error)?;
            Ok((name.to_owned(), digits(count).ok_or_else(error)?))
        })
        .collect()
}

fn build(
    name: Name,
    args: &Args<'_>,
    json: bool,
    input: &mut impl Read,
    terminal: bool,
) -> Result<Action, String> {
    let max = match name {
        Name::Serve | Name::Help | Name::Format => 0,
        Name::Read | Name::Open | Name::Rule | Name::Silent | Name::Why => 2,
        Name::Say => usize::MAX,
        _ => 1,
    };
    if args.positions.len() > max {
        return Err("Too many arguments.".into());
    }
    let lead = || args.string("--lead");
    let reason = || args.string("--reason");
    let word = || args.position(0, "seat word").map(str::to_owned);
    let id = String::new;
    Ok(Action::Send(match name {
        Name::Help => return Ok(Action::Print(help())),
        Name::Format => return formats().map(Action::Print),
        Name::Run => return options(args).map(Action::Carry),
        Name::Ask => return ask_options(args, input, terminal).map(Action::Ask),
        Name::Serve if args.has("--stop") => Command::ServeStop {},
        Name::Serve => Command::Serve {},
        Name::Join => Command::Join {
            word: word()?,
            family: args.string("--family"),
        },
        Name::Next => Command::Next {
            word: word()?,
            wait: args.has("--wait"),
        },
        Name::Read => {
            let value = args.position(1, "page or entry")?;
            let item = entry(value)
                .map(ReadItem::Entry)
                .or_else(|| digits(value).filter(|&n| n > 0).map(ReadItem::Page))
                .ok_or("Give a page or entry id.")?;
            Command::Read {
                word: word()?,
                item,
            }
        }
        Name::Say => say(args, input, terminal)?,
        Name::Open => Command::Open {
            id: id(),
            format: args.position(0, "format")?.to_owned(),
            question: args.position(1, "question")?.to_owned(),
            options: args.values("--option").map(str::to_owned).collect(),
            seats: args.number("--seats")?.ok_or("Give --seats.")?,
            width: args.number("--width")?,
            groups: args.number("--groups")?,
            ruling: args.has("--ruling"),
            stay: args.has("--stay"),
            again: args.has("--again"),
            families: pairs(args.values("--family"), "--family")?,
        },
        Name::Order => Command::Order {
            talk: talk(args.value("--talk").ok_or("Give --talk.")?)?,
            id: id(),
            text: args.position(0, "order text")?.to_owned(),
            from: args.string("--from"),
            retire: args
                .value("--retire")
                .map(|value| {
                    digits(value.strip_prefix('o').unwrap_or(value))
                        .filter(|&n| n > 0)
                        .ok_or("Give an order id for --retire.")
                })
                .transpose()?,
            lead: lead(),
        },
        Name::Rule => {
            let (name, run) = args
                .position(0, "talk and run")?
                .split_once("-o")
                .and_then(|(name, run)| Some((name, digits(run)?)))
                .ok_or("Give the talk and run in one argument.")?;
            let choice = match args.position(1, "option letter or none")? {
                "none" => None,
                value => Some(OptionId::parse(value).ok_or("Give an option letter or none.")?),
            };
            Command::Rule {
                talk: talk(name)?,
                id: id(),
                run,
                choice,
                reason: reason().unwrap_or_default(),
                lead: lead(),
            }
        }
        Name::Stop => Command::Stop {
            talk: args.talk(0)?,
            id: id(),
            reason: reason(),
            lead: lead(),
        },
        Name::Silent => Command::Silent {
            talk: args.talk(0)?,
            seat: args
                .position(1, "seat")?
                .strip_prefix('s')
                .and_then(digits)
                .and_then(SeatId::new)
                .ok_or("Give a seat such as s3.")?,
            at: None,
            lead: lead(),
        },
        Name::Due => {
            let words = args.has("--words");
            if !words && args.has("--lead") {
                return Err("Use --lead with --words.".into());
            }
            Command::Due {
                talk: args.talk(0)?,
                json,
                words,
                lead: lead(),
            }
        }
        Name::Watch => Command::Watch {
            talk: args.optional_talk()?,
            follow: args.has("--follow"),
        },
        Name::Result => Command::Result {
            talk: args.talk(0)?,
            json,
            person: false,
            details: args.has("--details"),
            same: args
                .values("--same")
                .map(Join::parse)
                .collect::<Option<_>>()
                .ok_or(
                    "Give two or more letters for --same, with = between them, for example C=D.",
                )?,
        },
        Name::Why => Command::Why {
            talk: args.talk(0)?,
            entry: args
                .positions
                .get(1)
                .map(|value| entry(value).ok_or("Give an entry id."))
                .transpose()?,
        },
        Name::Verify => Command::Verify {
            talk: args.optional_talk()?,
        },
    }))
}

fn models(args: &Args<'_>) -> Result<Vec<(Program, String, u16)>, String> {
    let mut models = Vec::new();
    for (program, flag) in [(Program::Claude, "--claude"), (Program::Codex, "--codex")] {
        for (model, n) in pairs(args.values(flag), flag)? {
            if !is_model(&model) {
                return Err(format!(
                    "The model name for {flag} is not valid. Use 1 to 64 letters, digits or signs of ._:/-[]. Start with a letter or a digit."
                ));
            }
            if n == 0 {
                return Err(format!("Give at least 1 seat for each {flag}."));
            }
            models.push((program, model, n));
        }
    }
    Ok(models)
}

fn options(args: &Args<'_>) -> Result<Options, String> {
    let talk = args.talk(0)?;
    let mut models = models(args)?;
    if models.is_empty() {
        return Err("Give at least one --claude or --codex.".into());
    }
    if args.has("--no-codex") {
        let seats: usize = models.iter().map(|(.., n)| usize::from(*n)).sum();
        models = run::without_codex(models).ok_or_else(|| {
            format!("--no-codex needs a --claude model. Run hall run {talk} --claude opus={seats} --no-codex.")
        })?;
    }
    let number = |flag, least, most| match args.number(flag)? {
        None => Ok(None),
        Some(n) if (least..=most).contains(&n) => Ok(Some(n)),
        Some(_) => Err(format!("Give a number from {least} to {most} for {flag}.")),
    };
    Ok(Options {
        talk,
        lead: args.string("--lead"),
        models,
        dir: args.string("--dir"),
        width: number("--width", 1, 50)?,
        retries: number("--retries", 0, 5)?.unwrap_or(2),
        starts: starts(args)?,
        details: args.has("--details"),
    })
}

fn starts(args: &Args<'_>) -> Result<Option<u16>, String> {
    match args.number("--starts")? {
        Some(0) => Err(format!(
            "Give a number from 1 to {} for --starts.",
            u16::MAX
        )),
        other => Ok(other),
    }
}

fn ask_options(
    args: &Args<'_>,
    input: &mut impl Read,
    terminal: bool,
) -> Result<run::ask::Ask, String> {
    let raw = args.position(0, "question")?;
    let question = if raw == "-" {
        if terminal {
            return Err(
                "Put the question on standard input. Use a pipe or a here-document.".into(),
            );
        }
        let mut question = stdin_text(input)?;
        if question.ends_with('\n') {
            question.pop();
        }
        question
    } else {
        raw.to_owned()
    };
    if question.trim().is_empty() {
        return Err("Give a question.".into());
    }
    let name = args.value("--format").or_else(|| Format::names().next());
    let format = name
        .and_then(|name| Format::builtin(name).ok())
        .ok_or("Choose a format from hall format.")?;
    let mut models = models(args)?;
    let named = !models.is_empty();
    let choose = !named && !args.has("--no-codex");
    if models.is_empty() {
        models.push((Program::Claude, "default".into(), 5));
    }
    let seats: usize = models.iter().map(|(.., n)| usize::from(*n)).sum();
    let (least, most) = format.seat_range();
    let seats = u16::try_from(seats).ok().filter(|n| (least..=most).contains(n))
        .ok_or_else(|| format!("This format needs {least} to {most} agents. Set the number with --claude or --codex."))?;
    if args.has("--no-codex") {
        models = run::without_codex(models).ok_or_else(|| {
            format!("--no-codex needs a --claude model. Run hall ask with the same question and --claude default={seats} --no-codex.")
        })?;
    }
    Ok(run::ask::Ask {
        question,
        format: format.name().to_owned(),
        options: args.values("--option").map(str::to_owned).collect(),
        seats,
        models,
        named,
        choose,
        lead: args.string("--lead"),
        dir: args.string("--dir"),
        starts: starts(args)?,
        details: args.has("--details"),
    })
}

fn say(args: &Args<'_>, input: &mut impl Read, terminal: bool) -> Result<Command, String> {
    let code = args.position(0, "act code")?;
    args.position(1, "answer kind")?;
    let mut head = args.positions[1..].to_vec();
    if head.iter().any(|word| word.starts_with("--")) {
        return Err("Put answer flags before --.".into());
    }
    for flag in ["--to", "--because", "--same"] {
        if args.has(flag) {
            head.push(flag);
            head.extend(args.values(flag));
        }
    }
    let body = body(input, terminal, &head)?;
    Ok(Command::Say {
        code: code.to_owned(),
        head: head.into_iter().map(str::to_owned).collect(),
        body,
    })
}

fn body(input: &mut impl Read, terminal: bool, head: &[&str]) -> Result<String, String> {
    if matches!(head, [word] if text::is_pass(word)) {
        return Ok(String::new());
    }
    if terminal {
        return if text::body_optional(head) {
            Ok(String::new())
        } else {
            Err("Put the answer text on standard input. Use a pipe or a here-document.".into())
        };
    }
    stdin_text(input)
}

fn stdin_text(input: &mut impl Read) -> Result<String, String> {
    let mut bytes = Vec::new();
    input
        .take((LINE_CAP + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read standard input.")?;
    if bytes.len() > LINE_CAP {
        return Err("Standard input is too long.".into());
    }
    String::from_utf8(bytes).map_err(|_| "Standard input is not UTF-8.".into())
}

#[cfg(test)]
mod tests;
