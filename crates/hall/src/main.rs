//! `hall`: one place where many agents take one decision.

mod client;
mod door;
mod host;
mod serve;
mod store;
mod wire;
mod writer;

use std::io::{self, Write};
use std::process::ExitCode;

use host::Home;

const WRONG_INPUT: u8 = 2;
const NO_CONTACT: u8 = 5;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let args: Vec<_> = args.iter().map(|arg| arg.to_str()).collect();
    let result = match args.as_slice() {
        [Some("serve")] => Home::discover().and_then(|home| serve::open(&home)),
        [Some("serve"), Some("--detached")] => {
            Home::discover().and_then(|home| serve::run(&home).map(|()| String::new()))
        }
        _ => {
            say(
                &mut io::stderr(),
                "Not a command of the hall. Use: hall serve",
            );
            return ExitCode::from(WRONG_INPUT);
        }
    };
    match result {
        Ok(text) => {
            if !text.is_empty() {
                say(&mut io::stdout(), &text);
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            say(&mut io::stderr(), &error.to_string());
            ExitCode::from(NO_CONTACT)
        }
    }
}

/// A reader that went away is not a failure of the command.
fn say(out: &mut impl Write, text: &str) {
    drop(writeln!(out, "{text}"));
}
