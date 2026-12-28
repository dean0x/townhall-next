//! `hall`: one place where many agents answer one question.

mod cli;
mod client;
mod door;
mod host;
mod run;
mod seat;
mod serve;
mod store;
mod wire;
mod writer;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [serve, detached] if serve == "serve" && detached == "--detached" => cli::detached(),
        _ => cli::run(&args),
    }
}
