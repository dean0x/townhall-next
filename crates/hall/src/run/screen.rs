//! What the runner shows for a question.

use super::ask::ready::Pays;
use super::*;
use crate::writer::Ends;
use hall_core::text::rows;

pub(super) enum Screen {
    Run,
    Ask {
        person: bool,
        format: String,
        purpose: String,
        about: u64,
        resumed: bool,
        /// What can pay, for each program of the talk.
        pays: Vec<Pays>,
        /// Set if the command named no program and the hall took Codex: the repair of Claude Code.
        claude_repair: Option<String>,
    },
}

impl Screen {
    pub(super) fn is_ask(&self) -> bool {
        matches!(self, Self::Ask { .. })
    }

    pub(super) fn person(&self) -> bool {
        matches!(self, Self::Ask { person: true, .. })
    }

    pub(super) fn pays(&self) -> Option<&[Pays]> {
        match self {
            Self::Run => None,
            Self::Ask { pays, .. } => Some(pays),
        }
    }

    /// The step that works when the hall itself took Codex and Codex can not work. To run without
    /// Codex, Claude Code must be ready first.
    pub(super) fn claude_step(&self) -> Option<String> {
        match self {
            Self::Ask {
                claude_repair: Some(repair),
                ..
            } => Some(format!(
                "The hall took Codex, because Claude Code is not ready. To use Claude Code, do this first:\n{repair}\nThen run the same command again."
            )),
            _ => None,
        }
    }
}

pub(super) enum Stopped {
    Signal,
    /// The programs of which no asked agent answered. It can be none.
    Programs(Vec<Program>),
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    Collect,
    Discuss,
    Vote,
}

impl Progress {
    pub(super) fn person_news(&mut self, due: &Due, now: Instant) -> Step<Option<String>> {
        if due.holding.is_empty() {
            return Ok(None);
        }
        let act = (due.run, due.step, due.lap);
        if let Some(shown) = self.shown.filter(|_| self.act == act) {
            if let [seat] = due.holding.as_slice()
                && due.holding.len() < self.asked
                && !self.said_late
                && now.saturating_duration_since(shown) >= LONG_STEP
            {
                self.said_late = true;
                return Ok(Some(format!(
                    "Agent {} is late. The others are done.",
                    seat.get()
                )));
            }
            return Ok(None);
        }
        let (Some(asked), Some(kind)) = (due.asked, &due.kind) else {
            return Err(Response::text(5, crate::wire::INCOMPATIBLE));
        };
        let verb = match kind {
            Kind::Collect => "collect",
            Kind::Discuss => "discuss",
            Kind::Vote => "give the",
        };
        let before = self
            .shown
            .filter(|_| self.act.0 == act.0 && due.last_closed == Some(self.act));
        let mut line = String::new();
        if before.is_some() {
            let missed = due
                .no_answer
                .iter()
                .find(|row| (row.run, row.step, row.lap) == self.act)
                .map_or(0, |row| row.seats.len());
            let Some(answered) = self.asked.checked_sub(missed) else {
                return Err(Response::text(5, crate::wire::INCOMPATIBLE));
            };
            line = format!("{answered} of {} answered. ", self.asked);
        }
        line.push_str(&format!("The agents {verb} {}.", due.name));
        *self = Self {
            act,
            asked,
            shown: Some(now),
            ..Self::default()
        };
        Ok(Some(line))
    }
}

impl Runner<'_> {
    pub(super) fn quoted_fault(&self, report: &Report, reason: &str) -> String {
        if self.screen.is_ask()
            && let Some(text) = report
                .fault_report
                .as_ref()
                .or(report.error.as_ref())
                .or_else(|| {
                    self.screen
                        .person()
                        .then(|| report.notes.iter().flatten().last())
                        .flatten()
                })
        {
            if self.screen.person() {
                return format!("Its program reports:\n{}", rows(text, true));
            }
            if let Some(head) = reason.strip_suffix(text) {
                return format!("{}\n{}", head.trim_end(), rows(text, true));
            }
        }
        reason.to_owned()
    }

    pub(super) fn ask_missing(&self) -> Option<String> {
        // The runner can not ask if the talk ended, so the text is true in both cases.
        self.screen.is_ask().then(|| {
            format!(
                "The process in the background ended. Nothing saved is lost.\n\
                 Run hall result {}. If it shows no result yet, run the same command again to go on.",
                self.talk
            )
        })
    }

    pub(super) fn due_command(&self) -> Command {
        Command::Due {
            talk: self.talk.clone(),
            json: true,
            words: false,
            lead: None,
        }
    }

    pub(super) fn agent_name(&self, i: usize) -> String {
        if self.screen.person() {
            format!("Agent {}", i + 1)
        } else {
            format!("s{}", i + 1)
        }
    }

    pub(super) fn person_plan(&mut self) {
        let Screen::Ask {
            about,
            resumed,
            ref pays,
            ref claude_repair,
            ..
        } = self.screen
        else {
            return;
        };
        let mut counts = Vec::new();
        for (program, name) in [(Program::Claude, "Claude"), (Program::Codex, "Codex")] {
            let n = self
                .seats
                .iter()
                .filter(|seat| self.models[seat.model].tool.program == program)
                .count();
            if n != 0 {
                counts.push(format!("{n} {name}"));
            }
        }
        let agents = counts.join(" and ");
        // Only one program can have its words in the first line.
        let words = match pays.as_slice() {
            [only] => only.words,
            _ => None,
        };
        let by = words.map_or_else(String::new, |words| format!(" {words}"));
        let plan = if resumed {
            format!(
                "{agents} agents go on with this question. They started {}{by}",
                times(self.used)
            )
        } else {
            format!("{agents} agents answer this together. They start about {about} times{by}")
        };
        let lines: String = pays
            .iter()
            .filter(|_| words.is_none())
            .map(|pays| format!("{}\n", pays.line))
            .collect();
        let folder = if claude_repair.is_some() {
            "Codex agents can read the files on this computer.".to_owned()
        } else if self
            .models
            .iter()
            .any(|model| model.tool.program == Program::Codex)
        {
            "A Codex agent can read all your files, also your AGENTS.md. OpenAI and the other agents can get this text.".to_owned()
        } else if self.work.is_given() {
            format!(
                "They see your question and can read this folder: {}",
                escape(&self.work.path.to_string_lossy())
            )
        } else {
            "They see only your question. Add --dir . to let them read this folder.".to_owned()
        };
        (self.show)(&format!(
            "{plan}, at most {}. Ctrl-C stops them.\n{lines}{folder}",
            self.cap
        ));
    }

    pub(super) fn ask_log_plan(&self) -> String {
        let Screen::Ask {
            ref format,
            ref purpose,
            about,
            resumed,
            ref pays,
            ..
        } = self.screen
        else {
            return String::new();
        };
        let first = if resumed {
            format!(
                "This question is open as {} ({}, {} seats). The hall goes on with it.",
                self.talk, format, self.all
            )
        } else {
            let purpose = purpose.split('.').next().unwrap_or_default();
            let mut chars = purpose.chars();
            let first: String = chars
                .next()
                .into_iter()
                .flat_map(char::to_lowercase)
                .collect();
            format!(
                "Talk {}, {}: the agents {first}{}. For other formats, run hall format.",
                self.talk,
                format,
                chars.as_str()
            )
        };
        let models: Vec<_> = self.models.iter().map(Model::label).collect();
        let starts = if resumed {
            format!("At most {} starts, {} used.", self.cap, self.used)
        } else {
            format!("About {about} starts, at most {}.", self.cap)
        };
        let lines: String = pays.iter().map(|pays| format!("{}\n", pays.line)).collect();
        format!(
            "{first}\n{} agents ({}). {starts} Ctrl-C stops them.\n{lines}",
            self.all,
            models.join(", ")
        )
    }

    pub(super) fn person_result(&self, due: &Due) -> Response {
        if due.ruling {
            return self.person_ruling();
        }
        let result = read_result(self.home, &self.talk, true);
        if result.exit != 0 {
            return Response::text(0, format!("Run hall result {}.", self.talk));
        }
        let mut text = format!("\n{}", result.text);
        if due.outcome == Some(Outcome::TooFew)
            && let Screen::Ask { about, .. } = self.screen
        {
            let details = format!("Details: hall result {} --details\n", self.talk);
            let at = text.strip_suffix(&details).map_or(text.len(), str::len);
            text.insert_str(at, &format!("To try again, run hall ask with the same question. It is a new question then, with about {about} new starts.\n"));
        }
        Response::text(0, text)
    }

    fn person_ruling(&self) -> Response {
        Response::text(
            0,
            format!(
                "\nThe agents are done, and the question waits for your decision.\n\
                 To decide, run: hall result {}. Its last lines name the command for your decision.\n",
                self.talk
            ),
        )
    }

    pub(super) fn person_failure(&mut self, i: usize, tries: u16, reason: &str) {
        if !self.gets_line(i) {
            return;
        }
        let agent = i + 1;
        if self.lines.failures.iter().any(|before| before == reason) {
            (self.show)(&format!(
                "Agent {agent} gave no answer, for the same reason."
            ));
        } else {
            self.lines.failures.push(reason.to_owned());
            (self.show)(&format!(
                "Agent {agent} gave no answer in {tries} tries. {reason}"
            ));
        }
    }

    pub(super) fn broken_lines(broken: &[(Program, &[SeatId])]) -> String {
        broken
            .iter()
            .map(|(program, seats)| {
                format!(
                    "No agent of {} could work: {}.\n",
                    program.name(),
                    seat_list(seats)
                )
            })
            .collect()
    }

    /// Say that the step does not wait for a seat whose program failed each try.
    pub(super) fn say_goes_on(&mut self, i: usize, asked: usize, is_later_round: bool) {
        if !self.gets_line(i) {
            return;
        }
        let told = self.seats.iter().filter(|seat| seat.told).count();
        let left = asked.saturating_sub(told);
        let name = self.agent_name(i);
        // A later round asks only a part of the agents, so its line has no numbers.
        let line = if self.screen.person() {
            if is_later_round {
                format!("This round goes on without {name}.")
            } else {
                format!("This step goes on without {name}, with {left} of {asked} agents.")
            }
        } else {
            let tries = self.seats[i].tries;
            let rest = if is_later_round {
                "This round goes on without it.".to_owned()
            } else {
                format!("This step goes on with {left} of {asked} agents.")
            };
            format!("{name} gave no answer after {tries} tries. {rest}")
        };
        (self.show)(&line);
    }

    /// The end of `ask` if the step waits for a program that does not work, and too few agents
    /// answered for `ask` to go on.
    pub(super) fn ask_stop(&mut self, due: &Due, broken: &[(Program, &[SeatId])]) -> Response {
        let Some((answered, asked)) = due.answered() else {
            return Response::text(5, crate::wire::INCOMPATIBLE);
        };
        let later = due.is_later_round();
        // A due seat was asked and did not answer. A later round asks only a part of the agents,
        // so there no answer at all says nothing about the other agents of a program.
        let gave_none = |program| {
            (!later && answered == 0)
                || self
                    .seats
                    .iter()
                    .enumerate()
                    .filter(|(_, seat)| self.models[seat.model].tool.program == program)
                    .all(|(i, _)| seat_at(i).is_some_and(|name| due.seats.contains(&name)))
        };
        let person = self.screen.person();
        let mut text = String::new();
        let mut down = Vec::new();
        for &(program, seats) in broken {
            let none = gave_none(program);
            if none {
                down.push(program);
            }
            if person {
                continue;
            }
            if none {
                text.push_str(&Self::broken_lines(&[(program, seats)]));
            } else {
                let tries = self.retries + 1;
                let seats = seat_list(seats);
                text.push_str(&format!("No answer after {tries} tries: {seats}.\n"));
            }
        }
        if later {
            text.push_str(&format!(
                "{} of {} agents gave no answer in this round. The hall goes on by itself only if fewer than half of all agents gave none.\n",
                due.seats.len(),
                self.all
            ));
        } else if answered > 0 {
            text.push_str(&format!(
                "{answered} of {asked} agents answered this step. The hall goes on by itself only if more than half answer.\n"
            ));
        }
        if !person {
            text.push_str(&format!(
                "{} is open, and nothing saved is lost.\n",
                self.talk
            ));
        }
        // `hall silent` ends no talk in a later round. No other step needs more than two answers or
        // half of them.
        if later || (answered >= 2 && answered * 2 >= asked) {
            let (is_many, commands) = self.silent_commands(broken);
            let run = if is_many {
                "run this command for each of them"
            } else {
                "run these commands"
            };
            let goes_on = if later {
                "round go on without these agents"
            } else {
                "step go on without the others"
            };
            text.push_str(&format!(
                "To let this {goes_on}, {run}, then run the same command again:\n{commands}"
            ));
            if !person {
                text.push_str(
                    "Without a terminal, add --lead and the lead word to each hall silent.",
                );
            }
        }
        self.stopped = Some(Stopped::Programs(down));
        Response::text(1, text.trim_end())
    }

    pub(super) fn finish_ask(&mut self, response: &mut Response, missing: &Result<u64, Error>) {
        if let Some(stop) = &self.stopped
            && let Some(line) = self.resume_line(stop)
        {
            add_line(&mut response.text, &line);
        }
        if self.screen.person() {
            add_line(&mut response.text, &self.person_totals(missing));
        } else {
            self.show_totals(missing);
        }
    }

    fn resume_line(&self, stop: &Stopped) -> Option<String> {
        #[derive(Deserialize)]
        struct Time {
            left: u64,
            ends: Ends,
            step: u16,
            name: String,
        }
        let reply = client::call_open(
            self.home,
            Request {
                door: Source::Relay,
                call: self.due_command(),
            },
        );
        let time = (reply.exit == 0)
            .then(|| parse::<Time>(reply).ok())
            .flatten();
        let Some(Time {
            left,
            ends,
            step,
            name,
        }) = time.filter(|t| t.left > 0)
        else {
            return match stop {
                Stopped::Signal => None,
                Stopped::Programs(_) if self.screen.person() => {
                    Some("The answers so far are saved. Run the same command to go on.".into())
                }
                Stopped::Programs(_) => {
                    Some("Repair the program, then run the same command again.".into())
                }
            };
        };
        let min = left.div_ceil(60);
        if !self.screen.person() {
            let limit = match ends {
                Ends::Step => format!("Step {step} ({name})"),
                Ends::Talk => "This talk".to_owned(),
            };
            return Some(format!(
                "{limit} ends in {min} min. Until then, the same command goes on from here.\nLater the talk can end with no result. The same command then opens a new talk."
            ));
        }
        let next = match stop {
            Stopped::Programs(programs) if !programs.is_empty() => {
                let names: Vec<_> = programs.iter().map(|program| program.name()).collect();
                format!(
                    "If {} can not work again until then, the question can start from zero.",
                    names.join(" and ")
                )
            }
            _ => "After that, the question can start from zero.".to_owned(),
        };
        Some(format!(
            "The answers so far count for the next {min} min. Run the same command in this time to go on.\n{next}"
        ))
    }

    fn program_totals(&self) -> impl Iterator<Item = (&'static str, Total)> {
        [(Program::Claude, "Claude Code"), (Program::Codex, "Codex")]
            .into_iter()
            .filter_map(|(program, name)| {
                let mut totals = self
                    .models
                    .iter()
                    .zip(&self.totals)
                    .filter(|(model, _)| model.tool.program == program);
                let (_, total) = totals.next()?;
                let mut sum = Total::default();
                sum.join(total);
                for (_, total) in totals {
                    sum.join(total);
                }
                Some((name, sum))
            })
    }

    pub(super) fn log_estimate(&self, text: &mut String) {
        let names: Vec<_> = self
            .program_totals()
            .filter_map(|(name, total)| total.price.map(|_| name))
            .collect();
        if !names.is_empty() {
            text.push_str(&format!(
                "\nThe price is an estimate of {}, not a bill.",
                names.join(" and ")
            ));
        }
    }

    fn person_totals(&self, missing: &Result<u64, Error>) -> String {
        let mut all = Total::default();
        for total in &self.totals {
            all.join(total);
        }
        let mut text = format!(
            "The agents started {}, at most {}. ",
            times(self.used),
            self.cap
        );
        let tokens = all
            .tokens
            .map_or_else(|| "No tokens reported".into(), |n| format!("{n} tokens"));
        text.push_str(&tokens);
        match missing {
            Ok(0) => (),
            Ok(1) => text.push_str(" without 1 start"),
            Ok(n) => text.push_str(&format!(" without {n} starts")),
            Err(_) => text.push_str(". Starts can be absent from these totals"),
        }
        text.push('.');
        for (name, total) in self.program_totals() {
            if let Some(price) = total.price {
                text.push_str(&format!(" {name} estimates ${price:.2}."));
            } else {
                text.push_str(&format!(" {name} gives no price."));
            }
        }
        if all.price.is_some() {
            text.push_str(" This is not a bill.");
        }
        text
    }
}

pub(super) fn times(n: u64) -> String {
    format!("{n} {}", if n == 1 { "time" } else { "times" })
}

fn add_line(text: &mut String, line: &str) {
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(line);
}
