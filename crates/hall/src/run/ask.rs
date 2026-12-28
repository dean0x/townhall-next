//! Open or find a talk before the runner starts any agent.

pub(super) mod ready;

use hall_core::engine::normal_form;
use hall_core::entry::{SeatId, TalkId};
use hall_core::format::Format;
use serde::Deserialize;

use super::{Options, Screen, Signals, Step, Work, offline, watch};
use crate::client;
use crate::host::Home;
use crate::seat::Program;
use crate::wire::{Command, Request, Response, Source};

pub struct Ask {
    pub question: String,
    pub format: String,
    pub options: Vec<String>,
    pub seats: u16,
    pub models: Vec<(Program, String, u16)>,
    /// The command names no program, so the hall can take the one that is ready.
    pub choose: bool,
    pub dir: Option<String>,
    pub starts: Option<u16>,
    pub details: bool,
}

pub fn run(door: Source, mut ask: Ask, person: bool, show: &mut dyn FnMut(&str)) -> Response {
    if !matches!(door, Source::Terminal) {
        return Response::text(2, "Run hall ask in your own terminal. No talk opened.");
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
    let (pays, claude_repair) = match ready::ready(
        &home,
        &mut ask.models,
        ask.choose,
        person,
        &signals.stop,
        show,
    ) {
        Ok(found) => found,
        Err(response) => return response,
    };
    let (talk, about, resumed) = match prepare(&home, door, &ask, person) {
        Ok(found) => found,
        Err(response) => return response,
    };
    let Ok(format) = Format::builtin(&ask.format) else {
        return need_talk();
    };
    super::run_with(
        &home,
        door,
        Options {
            talk: talk.as_str().to_owned(),
            lead: None,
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
    )
}

fn prepare(home: &Home, door: Source, ask: &Ask, person: bool) -> Step<(TalkId, u64, bool)> {
    if let Some(dir) = &ask.dir {
        client::greet_apart(home).map_err(offline)?;
        Work::given(home, dir).map_err(|error| {
            Response::text(2, format!("{error} Run hall ask with another folder."))
        })?;
    }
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
    if open.exit == 0 && data["words_saved"] == false {
        return Err(Response::text(
            5,
            "The question was saved, but the hall could not save its words. Run the same hall ask command again.",
        ));
    }
    let resumed = open.exit != 0 || data["new"] != true;
    let about = if resumed {
        resume(home, door, &talk, ask, person)?
    } else {
        data["starts"].as_u64().ok_or_else(need_talk)?
    };
    Ok((talk, about, resumed))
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

fn resume(home: &Home, door: Source, talk: &TalkId, ask: &Ask, person: bool) -> Step<u64> {
    let talk = talk.as_str();
    let call = Command::Run {
        talk: talk.to_owned(),
        lead: None,
    };
    let reply = client::call_open(home, Request { door, call });
    if reply.exit == 0 && reply.data.is_none() && waits_for_ruling(home, door, talk) {
        return Err(ruling(talk, person));
    }
    let saved: Inputs = reply
        .data
        .filter(|_| reply.exit == 0)
        .and_then(|data| serde_json::from_value(data).ok())
        .filter(|saved: &Inputs| Format::names().any(|name| name == saved.format))
        .ok_or_else(need_talk)?;
    if normal_form(&saved.question) != normal_form(&ask.question) {
        return Err(need_talk());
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
