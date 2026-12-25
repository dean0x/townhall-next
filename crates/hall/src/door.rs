//! The process checks the door before it authorizes a command.

use crate::wire::{Command, Source};

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Needs {
    Any,
    Terminal,
    Control,
    Lead,
}

pub fn needs(call: &Command) -> Needs {
    match call {
        Command::Order { .. }
        | Command::Rule { .. }
        | Command::Stop { .. }
        | Command::Run { .. } => Needs::Control,
        Command::ServeStop {} => Needs::Terminal,
        Command::Due { words: true, .. } => Needs::Lead,
        Command::Serve {}
        | Command::Open { .. }
        | Command::Join { .. }
        | Command::Next { .. }
        | Command::Read { .. }
        | Command::Say { .. }
        | Command::Due { words: false, .. }
        | Command::Watch { .. }
        | Command::Result { .. }
        | Command::Why { .. }
        | Command::Verify { .. } => Needs::Any,
    }
}

pub fn terminal(source: Source) -> bool {
    matches!(source, Source::Terminal)
}
