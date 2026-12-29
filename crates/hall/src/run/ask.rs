//! Open or find a talk before the runner starts any agent.

pub(super) mod ready;

use std::sync::atomic::Ordering;

use hall_core::engine::{normal_form, planned_starts};
use hall_core::entry::{SeatId, TalkId};
use hall_core::format::Format;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::{Options, Screen, Signals, Step, Work, offline, watch};
use crate::client;
use crate::host::Home;
use crate::seat::Program;
use crate::wire::{BAD_WORD, Command, Request, Response, Source};
use ready::Instead;

pub struct Ask {
    pub question: String,
    pub format: String,
    pub options: Vec<String>,
    pub seats: u16,
    pub models: Vec<(Program, String, u16)>,
    /// The command names a program with `--claude` or `--codex`.
    pub named: bool,
    /// The command names no program, so the hall can take the one that is ready.
    pub choose: bool,
    /// The lead word of an open talk, to go on with it.
    pub lead: Option<String>,
    pub dir: Option<String>,
    pub starts: Option<u16>,
    pub details: bool,
}

/// With `seen`, a person at a terminal reads each line of the hall.
pub fn run(
    door: Source,
    mut ask: Ask,
    person: bool,
    seen: bool,
    show: &mut dyn FnMut(&str),
) -> Response {
    let terminal = matches!(door, Source::Terminal);
    // Nobody can see a choice of the hall here, so an agent starts only what its command names.
    if !terminal && !ask.named {
        return name_the_agents(&ask);
    }
    if terminal && ask.lead.is_some() {
        return Response::text(2, "Use a terminal and leave out --lead.");
    }
    let home = match Home::discover() {
        Ok(home) => home,
        Err(error) => return offline(error),
    };
    // From here on a signal stops the check, and then the runner.
    let signals = Signals::new();
    if let Err(response) = watch(&signals.stop, &signals.send) {
        return response;
    }
    // Codex can read all files, so the hall takes it only where a person reads that.
    let instead = ask
        .choose
        .then_some(if seen { Instead::Take } else { Instead::Name });
    let (pays, claude_repair) =
        match ready::ready(&home, &mut ask.models, instead, person, &signals.stop, show) {
            Ok(found) => found,
            Err(response) => return response,
        };
    let Found {
        talk,
        about,
        resumed,
        new_word,
    } = match prepare(&home, door, &ask, person, show) {
        Ok(found) => found,
        // A signal can end the start of the process, and that is no fault. The open can have
        // reached the process, so the text does not say that no talk opened.
        Err(mut response) => {
            if signals.stop.load(Ordering::Relaxed) {
                response.exit = 1;
                response.text = if person {
                    "Stopped."
                } else {
                    "Stopped. Nothing saved is lost. Run the same command again."
                }
                .into();
            }
            return response;
        }
    };
    let Ok(format) = Format::builtin(&ask.format) else {
        return need_talk();
    };
    let response = super::run_with(
        &home,
        door,
        Options {
            talk: talk.as_str().to_owned(),
            lead: new_word.clone().or(ask.lead),
            models: ask.models,
            dir: ask.dir,
            width: None,
            retries: 2,
            starts: ask.starts,
            details: ask.details,
        },
        Screen::Ask {
            person,
            format: ask.format,
            purpose: format.purpose().into(),
            about,
            resumed,
            pays,
            claude_repair,
        },
        signals,
        show,
    );
    with_word(response, new_word.as_deref())
}

/// The refusal for an agent whose command names no program.
fn name_the_agents(ask: &Ask) -> Response {
    let about = Format::builtin(&ask.format)
        .ok()
        .and_then(|format| planned_starts(&format, ask.seats, &ask.options));
    let Some(about) = about else {
        return Response::text(2, "Choose a format from hall format.");
    };
    let seats = ask.seats;
    let cap = super::cap(ask.starts, seats.into());
    Response::text(
        2,
        format!(
            "The hall sees no person at a terminal, so name the agents: add --claude default={seats}.\n\
             {seats} agents make about {about} starts, at most {cap}, on the account of the user. No talk opened."
        ),
    )
}

/// A caller with `--json` reads the word of its new talk only here.
fn with_word(mut response: Response, word: Option<&str>) -> Response {
    if let Some(word) = word {
        let data = response
            .data
            .get_or_insert_with(|| Value::Object(Map::new()));
        if let Some(data) = data.as_object_mut() {
            data.insert("lead".into(), word.into());
        }
    }
    response
}

/// The talk that the runner carries.
struct Found {
    talk: TalkId,
    about: u64,
    resumed: bool,
    /// The lead word, if this command opened the talk for a caller that is not a terminal.
    new_word: Option<String>,
}

fn prepare(
    home: &Home,
    door: Source,
    ask: &Ask,
    person: bool,
    show: &mut dyn FnMut(&str),
) -> Step<Found> {
    if let Some(dir) = &ask.dir {
        client::greet_apart(home).map_err(offline)?;
        Work::given(home, dir).map_err(|error| {
            Response::text(2, format!("{error} Run hall ask with another folder."))
        })?;
    }
    match &ask.lead {
        Some(word) => by_word(home, door, ask, word),
        None => open(home, door, ask, person, show),
    }
}

/// `--lead` only goes on. The word names its talk, and nothing opens.
fn by_word(home: &Home, door: Source, ask: &Ask, word: &str) -> Step<Found> {
    let talk = word
        .split_once("-lead-")
        .and_then(|(talk, _)| TalkId::parse(talk))
        .ok_or_else(|| Response::text(2, BAD_WORD))?;
    let about = resume(home, door, &talk, ask, false, Some(word))?;
    Ok(Found {
        talk,
        about,
        resumed: true,
        new_word: None,
    })
}

fn open(
    home: &Home,
    door: Source,
    ask: &Ask,
    person: bool,
    show: &mut dyn FnMut(&str),
) -> Step<Found> {
    let call = Command::Open {
        id: String::new(),
        format: ask.format.clone(),
        question: ask.question.clone(),
        options: ask.options.clone(),
        seats: ask.seats,
        width: None,
        groups: None,
        ruling: false,
        stay: false,
        again: false,
        families: Vec::new(),
    };
    let open = client::call_apart(home, Request { door, call });
    let agent = !matches!(door, Source::Terminal);
    let new = open.exit == 0 && open.data.as_ref().is_some_and(|data| data["new"] == true);
    // Only the command that opened a talk can have its word. A repeat and a replay can not
    // prove who asked first.
    if agent
        && !new
        && let Some(talk) = named_talk(&open)
    {
        let talk = talk.as_str();
        return Err(Response::text(
            5,
            format!(
                "This question is open as {talk}. Give --lead, or type the command in your own terminal."
            ),
        ));
    }
    if !matches!(open.exit, 0 | 3) {
        return Err(Response::text(open.exit, open.text));
    }
    let Some(data) = open.data else {
        return Err(if open.exit == 0 {
            need_talk()
        } else {
            Response::text(open.exit, open.text)
        });
    };
    let talk = data["talk"]
        .as_str()
        .and_then(TalkId::parse)
        .ok_or_else(need_talk)?;
    // The word lives only here. No file and no later command gives it to an agent.
    let new_word = if agent && new {
        let word = data["lead"].as_str().ok_or_else(need_talk)?;
        show(&format!(
            "Lead word: {word}. To go on later, add --lead and this word to the same command."
        ));
        Some(word.to_owned())
    } else {
        None
    };
    if open.exit == 0 && data["words_saved"] == false {
        let how = if new_word.is_some() {
            " with --lead and the lead word"
        } else {
            ""
        };
        let end = Response::text(
            5,
            format!(
                "The question was saved, but the hall could not save its words. Run the same hall ask command again{how}."
            ),
        );
        return Err(with_word(end, new_word.as_deref()));
    }
    let about = if new {
        data["starts"].as_u64().ok_or_else(need_talk)?
    } else {
        resume(home, door, &talk, ask, person, None)?
    };
    Ok(Found {
        talk,
        about,
        resumed: !new,
        new_word,
    })
}

/// The talk of an open that made no new one. The refusal of a replay names it only in its text.
fn named_talk(open: &Response) -> Option<TalkId> {
    let data = open.data.as_ref().and_then(|data| data["talk"].as_str());
    let id = data.or_else(|| {
        let text = open.text.strip_suffix('.').filter(|_| open.exit == 5)?;
        Some(text.rsplit_once(" Talk: ")?.1)
    });
    id.and_then(TalkId::parse)
}

#[derive(Deserialize)]
struct Inputs {
    format: String,
    seats: u16,
    question: String,
    options: Vec<String>,
    starts: u64,
}

fn need_talk() -> Response {
    Response::text(
        5,
        "The hall could not read the open question. No agent started. Run hall watch.",
    )
}

/// Compare the command with the open talk, before any agent starts. Give its number of starts.
fn resume(
    home: &Home,
    door: Source,
    talk: &TalkId,
    ask: &Ask,
    person: bool,
    word: Option<&str>,
) -> Step<u64> {
    let talk = talk.as_str();
    let call = Command::Run {
        talk: talk.to_owned(),
        lead: word.map(str::to_owned),
    };
    let request = Request { door, call };
    // With a word no open came before, so this call can have to start the process.
    let reply = if word.is_some() {
        client::call(home, request, |_| Ok(()))
    } else {
        client::call_open(home, request)
    };
    if reply.exit == 0 && reply.data.is_none() && waits_for_ruling(home, door, talk) {
        return Err(ruling(talk, person));
    }
    // Without a word this is the repeat of an open whose answer was lost, or a talk that ended a
    // moment ago.
    if reply.exit == 3 {
        let new = if word.is_some() {
            "leave out --lead"
        } else {
            "run the same command again"
        };
        return Err(Response::text(
            3,
            format!("{talk} ended. Run hall result {talk}. For a new talk, {new}."),
        ));
    }
    if word.is_some() && reply.exit != 0 {
        return Err(reply);
    }
    let saved: Inputs = reply
        .data
        .filter(|_| reply.exit == 0)
        .and_then(|data| serde_json::from_value(data).ok())
        .filter(|saved: &Inputs| Format::names().any(|name| name == saved.format))
        .ok_or_else(need_talk)?;
    if normal_form(&saved.question) != normal_form(&ask.question) {
        return Err(match word {
            Some(_) => Response::text(
                2,
                format!(
                    "The lead word is for {talk}, and its question is another one. No agent started."
                ),
            ),
            None => need_talk(),
        });
    }
    let reason = if saved.format != ask.format {
        Some("another format")
    } else if saved.seats != ask.seats {
        Some("another number of agents")
    } else if normalized(&saved.options) != normalized(&ask.options) {
        Some("other options")
    } else {
        None
    };
    if let Some(reason) = reason {
        return Err(mismatch(talk, &saved, ask, reason, person));
    }
    Ok(saved.starts)
}

fn waits_for_ruling(home: &Home, door: Source, talk: &str) -> bool {
    let call = Command::Due {
        talk: talk.to_owned(),
        json: true,
        words: false,
        lead: None,
    };
    let reply = client::call_open(home, Request { door, call });
    #[derive(Deserialize)]
    struct Due {
        talk: String,
        ruling: bool,
        seats: Vec<SeatId>,
    }
    reply.exit == 0
        && super::parse::<Due>(reply)
            .is_ok_and(|due| due.talk == talk && due.ruling && due.seats.is_empty())
}

fn ruling(talk: &str, person: bool) -> Response {
    let text = if person {
        format!(
            "This question is open already. The agents are done, and it waits for your decision. Nothing started.\n\
                 To decide, run: hall result {talk}. Its last lines name the command for your decision."
        )
    } else {
        format!(
            "This question is open as {talk}. It waits for a ruling. No agent started. Run hall result {talk}."
        )
    };
    Response::text(2, text)
}

fn normalized(options: &[String]) -> Vec<String> {
    let mut names: Vec<_> = options.iter().map(|text| normal_form(text)).collect();
    names.sort_unstable();
    names
}

fn mismatch(talk: &str, saved: &Inputs, ask: &Ask, reason: &str, person: bool) -> Response {
    let Inputs {
        format,
        seats,
        options,
        ..
    } = saved;
    if person {
        let options = if options.is_empty() {
            ""
        } else {
            " Add the same --option texts as before."
        };
        // A program of this command is ready. The other one can be absent or signed out.
        let program = ask.models.first().map_or(Program::Claude, |model| model.0);
        let program = program.name();
        Response::text(
            2,
            format!(
                "This question is open already, with {reason}. Nothing started.\n\
             To go on with it, run: hall ask \"the same question\" --format {format} --{program} default={seats}{options}\n\
             To start new, run: hall stop {talk}. This ends the open question. Then run your command again."
            ),
        )
    } else {
        let difference = if reason == "other options" {
            "Your command has other options.".to_owned()
        } else {
            format!("Your command asks for {}, {} seats.", ask.format, ask.seats)
        };
        Response::text(
            2,
            format!(
                "This question is open as {talk} ({format}, {seats} seats). {difference}\n\
             No agent started. Use the same format, seats and options as before."
            ),
        )
    }
}
