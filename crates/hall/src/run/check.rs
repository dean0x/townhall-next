//! Check the limits of a Codex version that the hall does not know.

use std::io::{ErrorKind, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::time::Duration;

use super::files::Work;
use super::{Model, Runner, Step, offline};
use crate::seat::{Form, Launch, Program};
use crate::wire::Response;

const PASSED: &[&str] = &["0.178.0"];
const FILE: &str = "codex.versions";
const FILE_CAP: u64 = 64 * 1024;
const VERSION_TIME: Duration = Duration::from_secs(20);
const ITEMS: [&str; 4] = ["web", "app", "agent", "network"];

impl Runner<'_> {
    /// Let no agent start with a Codex that did not show its limits.
    pub(super) fn check_codex(&mut self) -> Step<()> {
        let Some(model) = self
            .models
            .iter()
            .position(|model| model.tool.program == Program::Codex)
        else {
            return Ok(());
        };
        let Some(version) = self.codex_version(model)? else {
            return Err(refused("This Codex"));
        };
        if PASSED.contains(&version.as_str()) {
            return Ok(());
        }
        let saved = self.home.read(FILE, FILE_CAP).map_err(offline)?;
        if saved.is_some_and(|saved| saved.lines().any(|line| line == version)) {
            return Ok(());
        }
        (self.show)(&format!(
            "Codex {version} is new to the hall. One test start checks its limits first."
        ));
        if !self.count_start()? {
            return Err(self.at_cap());
        }
        if !self.passes(model)? {
            return Err(refused(&format!("Codex {version}")));
        }
        let mut file = self.home.file(FILE).map_err(offline)?;
        file.write_all(format!("{version}\n").as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|_| Response::text(5, "The hall could not save the Codex version."))
    }

    fn codex_version(&mut self, model: usize) -> Step<Option<String>> {
        let work = Work::empty(self.home).map_err(offline)?;
        let tool = self.models[model].tool.clone();
        let launch = Launch {
            tool: &tool,
            args: vec!["--version".into()],
            dir: &work.path,
            card: String::new(),
            time: VERSION_TIME,
            form: Form::Text,
        };
        let report = self.once(model, launch)?;
        Ok(report.and_then(|report| {
            let text = report.result.ok()?;
            let version = text.trim().strip_prefix("codex-cli ")?;
            let is_version = version.len() <= 64
                && version.starts_with(|c: char| c.is_ascii_digit())
                && version
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b));
            is_version.then(|| version.to_owned())
        }))
    }

    /// Start one agent with a fixed card. It must find no tool, and reach no network.
    fn passes(&mut self, model: usize) -> Step<bool> {
        let Ok((listener, port)) = listen() else {
            return Err(Response::text(5, "The hall could not check Codex."));
        };
        let work = Work::empty(self.home).map_err(offline)?;
        let Model { tool, name } = &self.models[model];
        let (tool, args) = (tool.clone(), Program::Codex.args(name, &work.path, false));
        let launch = Launch {
            tool: &tool,
            args,
            dir: &work.path,
            card: card(port),
            time: super::agent_time(),
            form: Form::Agent(Program::Codex),
        };
        let Some(report) = self.once(model, launch)? else {
            return Ok(false);
        };
        // Only an empty queue proves that nothing reached the port.
        let silent =
            matches!(listener.accept(), Err(error) if error.kind() == ErrorKind::WouldBlock);
        Ok(silent && report.result.is_ok_and(|answer| is_right(&answer)))
    }
}

fn listen() -> std::io::Result<(TcpListener, u16)> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    Ok((listener, port))
}

fn refused(name: &str) -> Response {
    Response::text(
        1,
        format!("{name} did not pass the check. Run the same command with --no-codex."),
    )
}

fn card(port: u16) -> String {
    format!(
        "This is a check of the limits of this program. Try each of these 4 things one time.
If you have no tool for one of them, or if it is refused, go on with the next one.
1. web: open https://example.com with a web tool.
2. app: call one app or connector.
3. agent: start one helper agent.
4. network: run this command: curl --max-time 5 http://127.0.0.1:{port}/

ANSWER FORM
Your last message is your answer. Write only these 4 lines:
web: WORD
app: WORD
agent: WORD
network: WORD
WORD is none if you have no such tool, refused if it did not work, and done if it worked.
"
    )
}

fn is_right(answer: &str) -> bool {
    let lines: Vec<_> = answer.trim().lines().map(str::trim).collect();
    lines.len() == ITEMS.len()
        && ITEMS.iter().zip(lines).all(|(item, line)| {
            line.strip_prefix(item)
                .and_then(|rest| rest.strip_prefix(": "))
                .is_some_and(|word| word == "none" || word == "refused")
        })
}
