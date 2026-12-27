//! The process checks the door before it authorizes a command.

use std::ffi::OsString;
use std::fs::File;

use crate::wire::{Command, Source};

const AGENT_MARKS: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_SESSION_ID",
    "AI_AGENT",
    "CODEX_THREAD_ID",
    "CODEX_SESSION_ID",
    "CODEX_VERSION",
    "CODEX_CI",
    "CODEX_TOOL_CALL_ID",
    "CODEX_SANDBOX",
    "CODEX_SANDBOX_NETWORK_DISABLED",
];

pub fn source() -> Source {
    client_source(
        |mark| std::env::var_os(mark),
        || File::open("/dev/tty").is_ok(),
    )
}

fn client_source(
    mut env: impl FnMut(&str) -> Option<OsString>,
    tty: impl FnOnce() -> bool,
) -> Source {
    if !AGENT_MARKS.iter().any(|mark| env(mark).is_some()) && tty() {
        Source::Terminal
    } else {
        Source::Agent
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Needs {
    Any,
    Terminal,
    Control,
    Lead,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Access {
    Source,
    Lead,
    WrongWord,
    Refuse,
}

// Each case has a wire fixture and six expected decisions.
macro_rules! table {
    ($($pattern:pat => $need:ident, $fixture:literal, $expected:ident;)+) => {
        pub fn needs(call: &Command) -> Needs {
            match call { $($pattern => Needs::$need,)+ }
        }

        #[cfg(test)]
        pub fn command_names() -> std::collections::BTreeSet<String> {
            [$($fixture,)+].into_iter().map(|fixture| {
                let call: serde_json::Value = serde_json::from_str(fixture)
                    .unwrap_or_else(|error| panic!("{error}"));
                match call["op"].as_str() {
                    Some("serve_stop") => "serve".to_owned(),
                    Some(name) => name.to_owned(),
                    None => panic!("The door fixture has no command."),
                }
            }).collect()
        }

        #[cfg(test)]
        #[test]
        fn each_command_has_a_decision_for_each_door() {
            use Access::{Lead, Refuse, Source as Free, WrongWord};
            const ALL: [Access; 6] = [Free, Free, Free, Free, Free, Free];
            const TERMINAL: [Access; 6] = [Refuse, Free, Refuse, Refuse, Refuse, Refuse];
            const CONTROL: [Access; 6] = [Refuse, Free, Refuse, Lead, WrongWord, WrongWord];
            const LEAD: [Access; 6] = [Refuse, Refuse, Refuse, Lead, WrongWord, WrongWord];
            const DOORS: [(Source, Option<bool>); 6] = [
                (Source::Agent, None), (Source::Terminal, None), (Source::Relay, None),
                (Source::Agent, Some(true)), (Source::Agent, Some(false)), (Source::Agent, Some(false)),
            ];
            let mut mismatches = Vec::new();

            $(
                let call: Command = serde_json::from_str($fixture)
                    .unwrap_or_else(|error| panic!("{error}"));
                let actual = DOORS.map(|(source, proof)| access(needs(&call), source, proof)); if actual != $expected { mismatches.push(($fixture, actual, $expected)); }
            )+
            assert!(mismatches.is_empty(), "{mismatches:?}");

        }
    };
}

table! {
    Command::Serve {} => Any, r#"{"op":"serve"}"#, ALL;
    Command::ServeStop {} => Terminal, r#"{"op":"serve_stop"}"#, TERMINAL;
    Command::Open { .. } => Any, r#"{"op":"open","id":"req","format":"decision","question":"Where?","seats":3,"width":1}"#, ALL;
    Command::Join { .. } => Any, r#"{"op":"join","word":"s"}"#, ALL;
    Command::Next { .. } => Any, r#"{"op":"next","word":"s"}"#, ALL;
    Command::Read { .. } => Any, r#"{"op":"read","word":"s","item":{"page":1}}"#, ALL;
    Command::Say { .. } => Any, r#"{"op":"say","code":"c","body":"pass"}"#, ALL;
    Command::Order { .. } => Control, r#"{"op":"order","talk":"tabcd","id":"r","text":"Use A."}"#, CONTROL;
    Command::Rule { .. } => Control, r#"{"op":"rule","talk":"tabcd","id":"r","run":0}"#, CONTROL;
    Command::Stop { .. } => Control, r#"{"op":"stop","talk":"tabcd","id":"r"}"#, CONTROL;
    Command::Silent { .. } => Control, r#"{"op":"silent","talk":"tabcd","seat":3,"at":{"run":0,"step":1,"lap":1,"order":0}}"#, CONTROL;
    Command::Run { .. } => Control, r#"{"op":"run","talk":"tabcd"}"#, CONTROL;
    Command::Due { words: true, .. } => Lead, r#"{"op":"due","talk":"tabcd","words":true}"#, LEAD;
    Command::Due { words: false, .. } => Any, r#"{"op":"due","talk":"tabcd"}"#, ALL;
    Command::Watch { .. } => Any, r#"{"op":"watch"}"#, ALL;
    Command::Result { .. } => Any, r#"{"op":"result","talk":"tabcd","same":["C=D"]}"#, ALL;
    Command::Why { .. } => Any, r#"{"op":"why","talk":"tabcd"}"#, ALL;
    Command::Verify { .. } => Any, r#"{"op":"verify"}"#, ALL;
}

#[cfg(test)]
#[test]
fn only_an_unmarked_terminal_can_stop_the_process() {
    let stop = needs(&Command::ServeStop {});
    let decision = |mark: Option<&str>, terminal, value| {
        let detected = client_source(
            |key| (mark == Some(key)).then(|| OsString::from(value)),
            || terminal,
        );
        access(stop, detected, None)
    };
    assert_eq!(decision(None, true, ""), Access::Source);
    assert_eq!(decision(None, false, ""), Access::Refuse);
    let mut accepted = Vec::new();
    for mark in [
        "CLAUDECODE",
        "CLAUDE_CODE_ENTRYPOINT",
        "CLAUDE_CODE_SESSION_ID",
        "AI_AGENT",
        "CODEX_THREAD_ID",
        "CODEX_SESSION_ID",
        "CODEX_VERSION",
        "CODEX_CI",
        "CODEX_TOOL_CALL_ID",
        "CODEX_SANDBOX",
        "CODEX_SANDBOX_NETWORK_DISABLED",
    ] {
        for value in ["", "1"] {
            if decision(Some(mark), true, value) != Access::Refuse {
                accepted.push((mark, value));
            }
        }
    }
    assert!(
        accepted.is_empty(),
        "These agent marks were accepted: {accepted:?}"
    );
}

pub fn access(need: Needs, source: Source, lead: Option<bool>) -> Access {
    let terminal = matches!(source, Source::Terminal);
    match need {
        Needs::Any => Access::Source,
        Needs::Terminal if terminal => Access::Source,
        Needs::Terminal => Access::Refuse,
        Needs::Control | Needs::Lead => match lead {
            Some(true) => Access::Lead,
            Some(false) => Access::WrongWord,
            None if need == Needs::Control && terminal => Access::Source,
            None => Access::Refuse,
        },
    }
}
