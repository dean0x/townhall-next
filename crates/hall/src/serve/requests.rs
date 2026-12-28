//! Translate wire calls to the writer and to the committed views.

use std::fmt::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hall_core::engine::{Control, Extent, Refusal, Reply};
use hall_core::entry::{Place, RequestId, SeatId, TalkId};
use hall_core::format::StepKind;
use hall_core::integrity::word;
use hall_core::talk::MAIN;
use hall_core::text::{self, Field, escape};
use hall_core::view::{self, Receipt, ResultForm, Same, Viewer};
use serde_json::json;
use tokio::sync::Semaphore;

use crate::door::{self, Access, Needs};
use crate::store::{self, Loaded, Store};
use crate::wire::{Command, Limit, ReadItem, Response, Source};
use crate::writer::{
    self, Active, Answer, Answered, Ask, Call, NewTalk, Request, Snapshot, Writer,
};

const READERS: usize = 8;
const READER_WAIT: Duration = Duration::from_secs(3);
const VERIFY_LINES: usize = 20;
const VERIFY_ID_CHARS: usize = 160;
const WORD: &str = "Invalid seat or lead word. Check the word and run the same command again.";

#[derive(Debug)]
pub enum Refused {
    Writer(writer::Error),
    Word,
    Code,
    Door(String),
}

impl From<writer::Error> for Refused {
    fn from(error: writer::Error) -> Self {
        Self::Writer(error)
    }
}

impl Refused {
    pub fn bad_word(&self) -> bool {
        matches!(self, Self::Word | Self::Code)
    }

    pub fn response(self) -> Response {
        match self {
            Self::Writer(error) => {
                let mut response = Response::text(error.exit(), error.to_string());
                if let writer::Error::Duplicate(id) = error {
                    response.data = Some(json!({"talk":id.as_str()}));
                }
                response
            }
            Self::Word => Response::text(2, WORD),
            Self::Code => Response::text(
                2,
                "Not saved. Invalid act code. Get a new card with your seat word.",
            ),
            Self::Door(text) => Response::text(5, text),
        }
    }
}

type Result<T> = std::result::Result<T, Refused>;

#[derive(Clone)]
pub struct Dispatch {
    pub writer: Writer,
    home: PathBuf,
    owner: u32,
    readers: Arc<Semaphore>,
    verify_slot: Arc<Semaphore>,
    #[cfg(test)]
    verify_probe: Option<store::VerifyProbe>,
}

struct CancelVerify(store::VerifyControl);

impl Drop for CancelVerify {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

impl Dispatch {
    pub fn new(writer: Writer, home: PathBuf, owner: u32) -> Self {
        Self {
            writer,
            home,
            owner,
            readers: Arc::new(Semaphore::new(READERS)),
            verify_slot: Arc::new(Semaphore::new(1)),
            #[cfg(test)]
            verify_probe: None,
        }
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.writer.subscribe().borrow().clone()
    }

    async fn read<T: Send + 'static>(
        &self,
        work: impl FnOnce(Store) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let permit = tokio::time::timeout(READER_WAIT, self.readers.clone().acquire_owned())
            .await
            .map_err(|_| writer::Error::Busy)?
            .map_err(|_| writer::Error::Offline)?;
        let home = self.home.clone();
        let owner = self.owner;
        tokio::task::spawn_blocking(move || {
            let store = Store::reader(&home, owner).map_err(store_error)?;
            let result = work(store);
            drop(permit);
            result
        })
        .await
        .map_err(|_| writer::Error::Offline)?
    }

    pub async fn lookup(&self, state: &Snapshot, id: TalkId) -> Result<Option<Active>> {
        if state.offline {
            return Err(writer::Error::Offline.into());
        }
        if let Some(active) = state.talk(&id)? {
            return Ok(Some(active.clone()));
        }
        self.read(move |store| {
            Ok(store
                .replay(&id)
                .map_err(|error| writer::unreadable(&error))?
                .map(|saved| Active {
                    saved: Arc::new(saved),
                    anchor: Instant::now(),
                    frozen: false,
                }))
        })
        .await
    }

    pub async fn seat(&self, raw: &str) -> Result<(TalkId, SeatId)> {
        let (id, raw_seat) = word_prefix(raw).ok_or(Refused::Word)?;
        let seat = raw_seat
            .strip_prefix('s')
            .and_then(|s| s.parse().ok())
            .and_then(SeatId::new)
            .ok_or(Refused::Word)?;
        let active = self
            .lookup(&self.snapshot(), id.clone())
            .await?
            .ok_or(Refused::Word)?;
        let saved = &active.saved;
        let roster = saved.talk.roster().ok_or(writer::Error::Damaged)?;
        if !roster.seats.contains(&seat) || !same_word(raw, &word(&id, Some(seat), &saved.key)) {
            return Err(Refused::Word);
        }
        Ok((id, seat))
    }

    async fn control(
        &self,
        need: Needs,
        id: &TalkId,
        source: Source,
        lead: Option<String>,
    ) -> Result<Control> {
        let proof = if let Some(lead) = lead {
            if word_prefix(&lead).is_some_and(|(talk, name)| &talk == id && name == "lead") {
                let active = self.lookup(&self.snapshot(), id.clone()).await?;
                Some(active.is_some_and(|active| valid_lead(&active.saved, &lead)))
            } else {
                Some(false)
            }
        } else {
            None
        };
        match door::access(need, source, proof) {
            Access::Lead => Ok(Control::Lead(source.into())),
            Access::Source => Ok(Control::Terminal),
            Access::WrongWord => Err(Refused::Word),
            Access::Refuse => Err(writer::Error::NeedsControl(id.clone()).into()),
        }
    }

    pub async fn submit(&self, request: Request, who: Who) -> Result<Response> {
        let answer = self.writer.try_submit(request)?;
        #[cfg(debug_assertions)]
        super::probe::event("queued");
        let answer = answer.await.map_err(|_| writer::Error::Offline)?;
        if matches!(answer, Err(writer::Error::NoTalk))
            && matches!(who, Who::Code(..) | Who::Relay(_))
        {
            return Err(Refused::Code);
        }
        match answer? {
            Answered::Opened(open) => Ok(opened(open)),
            Answered::View(view) => output(*view),
            Answered::Act(Reply::Refused(Refusal::Code), _) => Err(Refused::Code),
            Answered::Act(reply, saved) => {
                let response = receipt(&saved, reply, who)?;
                Ok(match reply {
                    Reply::Refused(Refusal::Full) => response.with_limit(Limit::Seat),
                    Reply::Refused(Refusal::TalkFull) => response.with_limit(Limit::Talk),
                    _ => response,
                })
            }
        }
    }

    pub async fn call(&self, source: Source, command: Command) -> Result<Response> {
        let fields = before_access(&command);
        let code = match &command {
            Command::Say { code, .. } => Some(code.as_str()),
            _ => None,
        };
        if !fields.is_empty() || code.is_some() {
            writer::check_text(&fields, code, &self.snapshot())?;
        }
        let need = door::needs(&command);
        let door = source.into();
        let (id, call, who) = match command {
            Command::Serve {} => {
                return Ok(Response::text(
                    0,
                    super::open_text(env!("CARGO_PKG_VERSION")),
                ));
            }
            Command::Open {
                id,
                format,
                question,
                options,
                seats,
                width,
                groups,
                ruling,
                stay,
                again,
                families,
            } => {
                return self
                    .submit(
                        Request::Open(NewTalk {
                            id: request_id(id)?,
                            format,
                            question,
                            options,
                            seats,
                            width: width.unwrap_or(default_width(seats)),
                            groups: groups.unwrap_or(1),
                            ruling,
                            stay,
                            again,
                            families,
                            door,
                        }),
                        Who::Person,
                    )
                    .await;
            }
            Command::Join { word, family } => {
                let (id, seat) = self.seat(&word).await?;
                (id, Call::Join { seat, family, door }, Who::Seat(seat))
            }
            Command::Next { word, wait } => {
                let (id, seat) = self.seat(&word).await?;
                return self
                    .show(
                        id,
                        seat,
                        source,
                        Ask::Next {
                            wait,
                            relay: matches!(source, Source::Relay),
                        },
                    )
                    .await;
            }
            Command::Read { word, item } => {
                let (id, seat) = self.seat(&word).await?;
                let ask = match item {
                    ReadItem::Page(page) => Ask::Page { page, wait: false },
                    ReadItem::Entry(id) => Ask::Entry(id),
                };
                return self.show(id, seat, source, ask).await;
            }
            Command::Say { code, head, body } => {
                let id = code
                    .split_once('-')
                    .and_then(|(id, _)| talk_id(id).ok())
                    .ok_or(Refused::Code)?;
                let (answer, who) = if matches!(source, Source::Relay) {
                    (Answer::Relay(body), Who::Relay(code.clone()))
                } else {
                    let pass = matches!(&head[..], [word] if text::is_pass(word));
                    (Answer::Cli { head, body }, Who::Code(code.clone(), pass))
                };
                (id, Call::Say { code, answer, door }, who)
            }
            Command::Order {
                talk,
                id,
                text,
                from,
                retire,
                lead,
            } => {
                let talk = talk_id(&talk)?;
                let actor = self.control(need, &talk, source, lead).await?;
                (
                    talk,
                    Call::Order {
                        id: request_id(id)?,
                        actor,
                        text,
                        from,
                        retire,
                    },
                    Who::Control(actor),
                )
            }
            Command::Rule {
                talk,
                id,
                run,
                choice,
                reason,
                lead,
            } => {
                let talk = talk_id(&talk)?;
                let actor = self.control(need, &talk, source, lead).await?;
                (
                    talk,
                    Call::Rule {
                        id: request_id(id)?,
                        actor,
                        run,
                        choice,
                        reason,
                    },
                    Who::Control(actor),
                )
            }
            Command::Stop {
                talk,
                id,
                reason,
                lead,
            } => {
                let talk = talk_id(&talk)?;
                let actor = self.control(need, &talk, source, lead).await?;
                (
                    talk,
                    Call::Stop {
                        id: request_id(id)?,
                        actor,
                        reason,
                    },
                    Who::Control(actor),
                )
            }
            Command::Silent {
                talk,
                seat,
                at,
                lead,
            } => {
                let talk = talk_id(&talk)?;
                let actor = self.control(need, &talk, source, lead).await?;
                let at = at.map(|at| {
                    let place = Place {
                        track: MAIN,
                        run: at.run,
                        step: at.step,
                        lap: at.lap,
                    };
                    (place, at.order)
                });
                (talk, Call::Silent { seat, actor, at }, Who::Control(actor))
            }
            Command::Run { talk, lead } => {
                let talk = talk_id(&talk)?;
                self.control(need, &talk, source, lead).await?;
                return can_run(&self.active(talk).await?.saved);
            }
            Command::Due {
                talk,
                json,
                words: _,
                lead,
            } => {
                let talk = talk_id(&talk)?;
                return self.due(talk, source, need, json, lead).await;
            }
            Command::Result {
                talk,
                json,
                details,
                same,
                person,
            } => {
                if person
                    && matches!(source, Source::Terminal)
                    && !json
                    && !details
                    && same.is_empty()
                {
                    return self
                        .view(talk_id(&talk)?, view::Request::ResultPerson(()))
                        .await;
                }
                let form = if json {
                    ResultForm::Json
                } else if details {
                    ResultForm::Details
                } else {
                    ResultForm::Short
                };
                let request = match form {
                    _ if !same.is_empty() => view::Request::ResultSame(Same { joins: &same, form }),
                    ResultForm::Short => view::Request::Result(()),
                    ResultForm::Details => view::Request::ResultDetails(()),
                    ResultForm::Json => view::Request::ResultJson(()),
                };
                return self.view(talk_id(&talk)?, request).await;
            }
            Command::Why { talk, entry } => {
                let active = self.active(talk_id(&talk)?).await?;
                return tokio::task::spawn_blocking(move || {
                    render(&active.saved, Viewer::Person, view::Request::Why(entry))
                })
                .await
                .map_err(|_| writer::Error::Offline)?;
            }
            Command::Watch { talk, .. } => {
                return self
                    .watch(&self.snapshot(), talk.as_deref())
                    .await
                    .map(|(response, _)| response);
            }
            Command::Verify { talk } => {
                return self.verify(talk.as_deref().map(talk_id).transpose()?).await;
            }
            Command::ServeStop {} => return Err(writer::Error::Input.into()),
        };
        self.submit(Request::Talk { id, call }, who).await
    }

    pub async fn show(
        &self,
        id: TalkId,
        seat: SeatId,
        source: Source,
        ask: Ask,
    ) -> Result<Response> {
        self.submit(
            Request::Talk {
                id,
                call: Call::Show {
                    seat,
                    door: source.into(),
                    ask,
                },
            },
            Who::Seat(seat),
        )
        .await
    }

    async fn active(&self, id: TalkId) -> Result<Active> {
        self.lookup(&self.snapshot(), id)
            .await?
            .ok_or_else(|| writer::Error::Input.into())
    }

    async fn due(
        &self,
        id: TalkId,
        source: Source,
        need: Needs,
        json: bool,
        lead: Option<String>,
    ) -> Result<Response> {
        let active = self.active(id.clone()).await?;
        let saved = &active.saved;
        let proof = lead.as_ref().map(|lead| valid_lead(saved, lead));
        let words = match door::access(need, source, proof) {
            Access::Lead => true,
            Access::Source => false,
            Access::WrongWord => return Err(Refused::Word),
            Access::Refuse => {
                return Err(Refused::Door(format!(
                    "Give the lead word with --lead for hall due {} --words.",
                    id.as_str()
                )));
            }
        };
        let request = if json {
            view::Request::DueJson(())
        } else {
            view::Request::Due(())
        };
        let mut answer = render(saved, Viewer::Person, request)?;
        if let Some(serde_json::Value::Object(data)) = &mut answer.data {
            let (place, plan) = saved.talk.current(MAIN).ok_or(writer::Error::Damaged)?;
            let index = usize::from(place.step.checked_sub(1).ok_or(writer::Error::Damaged)?);
            let step = saved
                .talk
                .format()
                .steps()
                .get(index)
                .ok_or(writer::Error::Damaged)?;
            let kind = match step.kind {
                StepKind::Collect => "collect",
                StepKind::Discuss => "discuss",
                StepKind::Vote => "vote",
            };
            data.insert("asked".into(), json!(plan.eligible.len()));
            data.insert("kind".into(), json!(kind));
            if matches!(source, Source::Relay) {
                let closed = saved
                    .talk
                    .last_closed(MAIN)
                    .map(|place| (place.run, place.step, place.lap));
                data.insert("last_closed".into(), json!(closed));
                let outcome = saved.talk.result(MAIN).and_then(|result| result.outcome);
                data.insert("outcome".into(), json!(outcome));
            }
            if let Some((left, ends)) = active.remaining(Instant::now()) {
                data.insert("left".into(), json!(left.as_secs()));
                data.insert("ends".into(), json!(ends));
            }
        }
        if words {
            let mut entries = Vec::new();
            let due = saved.talk.due(MAIN).ok_or(writer::Error::Damaged)?;
            for seat in due.seats {
                let word = word(&id, Some(seat), &saved.key);
                writeln!(answer.text, "{seat} {word}").map_err(|_| writer::Error::Damaged)?;
                entries.push(json!({"seat":seat,"word":word}));
            }
            if let Some(serde_json::Value::Object(data)) = &mut answer.data {
                data.insert("words".into(), json!(entries));
            }
        }
        Ok(answer)
    }

    async fn view(&self, id: TalkId, request: view::Request<'_>) -> Result<Response> {
        let active = self.active(id).await?;
        render(&active.saved, Viewer::Person, request)
    }

    pub async fn watch(&self, state: &Snapshot, talk: Option<&str>) -> Result<(Response, bool)> {
        if state.offline {
            return Err(writer::Error::Offline.into());
        }
        if let Some(talk) = talk {
            let active = self
                .lookup(state, talk_id(talk)?)
                .await?
                .ok_or(writer::Error::Input)?;
            let ended = active.saved.ended;
            return Ok((watch_line(&active)?, ended));
        }
        let mut text = String::new();
        for active in state.open.values() {
            text.push_str(&watch_line(active)?.text);
        }
        for (id, error) in &state.unreadable {
            writeln!(text, "{}: {error}", id.as_str()).map_err(|_| writer::Error::Damaged)?;
        }
        if state.invalid_open != 0 {
            text.push_str("Some talks have damaged ids. Run hall verify.\n");
        }
        if text.is_empty() {
            text.push_str("No open talks. Run hall format.\n");
        }
        Ok((Response::text(0, text), state.open.is_empty()))
    }

    async fn verify(&self, id: Option<TalkId>) -> Result<Response> {
        let permit = self
            .verify_slot
            .clone()
            .try_acquire_owned()
            .map_err(|_| writer::Error::Busy)?;
        let control = store::VerifyControl::default();
        #[cfg(test)]
        let control = {
            let mut control = control;
            control.probe = self.verify_probe.clone();
            control
        };
        let _cancel = CancelVerify(control.clone());
        self.read(move |mut store| {
            let _permit = permit;
            let mut healthy = 0usize;
            let mut damaged = Unread::default();
            let mut newer = Unread::default();
            let result =
                store.verify_cancellable(id.as_ref(), &control, |name, result| match result {
                    Ok(()) => healthy = healthy.saturating_add(1),
                    Err(store::Error::NewerTalk) => {
                        newer.add(name, &writer::Error::Newer.to_string())
                    }
                    Err(_) => damaged.add(name, "damaged."),
                });
            let store_damaged = match result {
                Ok(true) => false,
                Ok(false) => return Ok(Response::text(1, "No such talk. Run hall watch.")),
                Err(store::Error::Damage) => true,
                Err(error) => return Err(store_error(error)),
            };
            if id.is_some() && newer.count != 0 {
                return Ok(Response::text(1, writer::Error::Newer.to_string()));
            }
            Ok(verified(healthy, damaged, newer, store_damaged))
        })
        .await
    }
}

/// The talks of one kind that a check could not read. It keeps only the first lines.
#[derive(Default)]
struct Unread {
    count: usize,
    lines: Vec<String>,
}

impl Unread {
    fn add(&mut self, name: &str, state: &str) {
        self.count = self.count.saturating_add(1);
        if self.lines.len() < VERIFY_LINES {
            let mut label = name.chars().take(VERIFY_ID_CHARS).collect::<String>();
            if label.len() < name.len() {
                label.push_str("...");
            }
            self.lines.push(format!("{label}: {state}"));
        }
    }

    fn lines(mut self, kind: &str) -> Vec<String> {
        let rest = self.count.saturating_sub(self.lines.len());
        if rest != 0 {
            self.lines.push(format!("{rest} more {kind}."));
        }
        self.lines
    }
}

fn verified(healthy: usize, damaged: Unread, newer: Unread, store_damaged: bool) -> Response {
    let checked = healthy.saturating_add(damaged.count);
    let has_damage = damaged.count != 0 || store_damaged;
    let mut lines = vec![if has_damage {
        format!("Checked {checked} talks. {} have damage.", damaged.count)
    } else {
        format!("Checked {checked} talks. No damage found.")
    }];
    lines.extend(damaged.lines("damaged talks"));
    if store_damaged {
        lines.push("The store has damaged pages or indexes.".into());
    }
    lines.extend(newer.lines("talks of a newer hall"));
    if lines.len() == 1 {
        return Response::text(0, format!("{} Run hall watch.", lines.join("")));
    }
    lines.push(if has_damage {
        "Keep the store for inspection. Run hall watch.".into()
    } else {
        "Run hall watch.".into()
    });
    Response::text(1, lines.join("\n"))
}

pub enum Who {
    Person,
    Seat(SeatId),
    Code(String, bool),
    Relay(String),
    Control(Control),
}

/// The answer to a runner.
fn relayed(saved: &Loaded, reply: Reply, code: &str) -> Result<Response> {
    match reply {
        Reply::Refused(Refusal::Full) => {
            return Ok(Response::text(
                reply.exit(),
                "Not saved. The seat has reached its limit.",
            ));
        }
        Reply::Refused(Refusal::TalkFull) => {
            return Ok(Response::text(
                reply.exit(),
                format!(
                    "Not saved. The talk has reached its limit. Run hall stop {}.",
                    saved.talk.id().as_str()
                ),
            ));
        }
        _ => (),
    }
    let viewer = saved
        .talk
        .act_seat(code, &saved.key)
        .map_or(Viewer::Person, Viewer::Seat);
    let mut response = render(saved, viewer, view::Request::RelayReceipt(reply))?;
    if let Reply::Saved(id) | Reply::Late(id) = reply {
        response.data = Some(json!({"entry":id}));
    }
    Ok(response)
}

/// With 5 agents at a time, a step of a large talk would take too many rounds.
fn default_width(seats: u16) -> u16 {
    if seats > 50 { 16 } else { 5 }
}

/// What a runner needs to go on with an open talk.
#[derive(serde::Serialize)]
struct Inputs<'a> {
    seats: usize,
    width: u16,
    format: &'a str,
    question: &'a str,
    options: Vec<&'a str>,
    starts: u32,
}

/// The answer has data only if a runner has work to do.
fn can_run(saved: &Loaded) -> Result<Response> {
    let id = saved.talk.id().as_str();
    let due = saved.talk.due(MAIN).ok_or(writer::Error::Damaged)?;
    let roster = saved.talk.roster().ok_or(writer::Error::Damaged)?;
    if saved.ended {
        return Ok(Response::text(
            3,
            format!("{id} ended. Run hall result {id}."),
        ));
    }
    if due.ruling && due.seats.is_empty() {
        return Ok(Response::text(
            0,
            format!(
                "{id} waits for a ruling.\n{}\nRun hall result {id}.",
                view::RULING
            ),
        ));
    }
    let mut response = Response::text(0, format!("{id} is open. Run hall due {id}."));
    let question = saved
        .talk
        .question()
        .and_then(|id| saved.talk.entry(id))
        .and_then(|entry| entry.body.as_deref())
        .ok_or(writer::Error::Damaged)?;
    response.data = Some(json!(Inputs {
        seats: roster.seats.len(),
        width: roster.width,
        format: saved.talk.format().name(),
        question,
        options: saved.talk.given_options().ok_or(writer::Error::Damaged)?,
        starts: saved.talk.extent().ok_or(writer::Error::Damaged)?.starts,
    }));
    Ok(response)
}

fn receipt(saved: &Loaded, reply: Reply, who: Who) -> Result<Response> {
    let (viewer, pass) = match who {
        Who::Person | Who::Control(Control::Terminal) => (Viewer::Person, false),
        Who::Control(Control::Lead(_)) => (Viewer::Lead, false),
        Who::Seat(seat) => (Viewer::Seat(seat), false),
        Who::Code(code, pass) => match saved.talk.act_seat(&code, &saved.key) {
            Some(seat) => (Viewer::Seat(seat), pass),
            None => (Viewer::Person, false),
        },
        Who::Relay(code) => return relayed(saved, reply, &code),
    };
    let word = match viewer {
        Viewer::Seat(seat) => Some(word(saved.talk.id(), Some(seat), &saved.key)),
        Viewer::Person | Viewer::Lead => None,
    };
    render(
        saved,
        viewer,
        view::Request::Receipt(Receipt {
            reply,
            word: word.as_deref(),
            submitted_pass: pass,
        }),
    )
}

fn opened(open: writer::Opened) -> Response {
    let talk = open.id.as_str();
    let mut text = format!(
        "Opened {talk}. Saved as {}.\nLead word: {}\n",
        open.entry, open.lead
    );
    let mut seats = Vec::new();
    for (seat, word, family) in open.seats {
        text.push_str(&format!("{seat}: hall join {word}"));
        if let Some(family) = &family {
            text.push_str(&format!(" --family {}", escape(family)));
        }
        text.push('\n');
        seats.push(json!({"seat":seat,"word":word,"family":family}));
    }
    if let Some((role, seat)) = open.single {
        text.push_str(&format!("{seat} is the {role}.\n"));
    }
    if open.groups > 1 {
        text.push_str(&format!(
            "The seats are in {} blind groups. The hall keeps discussions in their groups until the last vote ends.\n\
             A seat word lets you read that seat's card, with its group's discussion. To stay blind, do not use the seat words yourself.\n",
            open.groups
        ));
    }
    text.push_str(&extent(open.extent));
    text.push_str(&format!("Run hall watch {talk}.\n"));
    if !open.words_saved {
        text.push_str("The talk was saved, but the words file was not. Run the same hall open command again.\n");
    }
    let mut answer = Response::text(0, text);
    answer.data = Some(
        json!({"talk":talk,"entry":open.entry,"lead":open.lead,"seats":seats,"words_saved":open.words_saved,
               "starts":open.extent.starts,"new":open.new}),
    );
    answer
}

fn extent(extent: Extent) -> String {
    let mut text = format!(
        "At most {} starts of agents and {}. A retry adds starts, and an order can add both.\n",
        extent.starts,
        hours(extent.time)
    );
    if !extent.ruling.is_zero() {
        text.push_str(&format!(
            "The ruling can take {} more.\n",
            hours(extent.ruling)
        ));
    }
    text
}

fn hours(time: Duration) -> String {
    let minutes = time.as_secs().div_ceil(60);
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

fn watch_line(active: &Active) -> Result<Response> {
    render(
        &active.saved,
        Viewer::Person,
        view::Request::Watch(active.elapsed(Instant::now())),
    )
}

fn render(saved: &Loaded, viewer: Viewer, request: view::Request<'_>) -> Result<Response> {
    output(view::render(&saved.talk, MAIN, viewer, request).map_err(|_| writer::Error::Damaged)?)
}

fn output(view: view::Output) -> Result<Response> {
    let mut response = Response::text(view.exit, view.text);
    response.data = if let Some(data) = view.data {
        Some(serde_json::to_value(data).map_err(|_| writer::Error::Damaged)?)
    } else {
        view.page.map(|page| match page.left.zip(page.due) {
            Some((left, due)) => {
                json!({"pages":page.pages,"code":page.act_code,"left":left.as_secs(),"due":due})
            }
            None => json!({"pages":page.pages,"code":page.act_code}),
        })
    };
    Ok(response)
}

fn valid_lead(saved: &Loaded, lead: &str) -> bool {
    same_word(lead, &word(saved.talk.id(), None, &saved.key))
}

fn same_word(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |diff, (a, b)| diff | (a ^ b))
            == 0
}

fn word_prefix(raw: &str) -> Option<(TalkId, &str)> {
    if raw.len() > 160 {
        return None;
    }
    let (id, rest) = raw.split_once('-')?;
    let (name, _) = rest.split_once('-')?;
    Some((TalkId::parse(id)?, name))
}

pub fn talk_id(id: &str) -> Result<TalkId> {
    if id.len() > 160 {
        return Err(writer::Error::Input.into());
    }
    TalkId::parse(id).ok_or_else(|| writer::Error::Input.into())
}

fn request_id(id: String) -> Result<RequestId> {
    RequestId::new(id).ok_or_else(|| writer::Error::Input.into())
}

fn store_error(error: store::Error) -> Refused {
    match error {
        store::Error::Damage => writer::Error::Damaged.into(),
        _ => writer::Error::Offline.into(),
    }
}

// The writer checks again against the state of the batch.
fn before_access(call: &Command) -> Vec<(Field, &str)> {
    match call {
        Command::Join { family, .. } => family
            .iter()
            .map(|family| (Field::Family, family.as_str()))
            .collect(),
        Command::Open {
            id,
            format,
            question,
            options,
            families,
            ..
        } => writer::open_fields(id, format, question, options, families),
        Command::Say { head, body, .. } => head
            .iter()
            .map(|value| (Field::AnswerHead, value.as_str()))
            .chain([(Field::Answer, body.as_str())])
            .collect(),
        Command::Order { id, text, from, .. } => [
            (Field::AnswerHead, id.as_str()),
            (Field::Order, text.as_str()),
        ]
        .into_iter()
        .chain(from.iter().map(|value| (Field::Order, value.as_str())))
        .collect(),
        Command::Rule { id, reason, .. } => vec![
            (Field::AnswerHead, id.as_str()),
            (Field::Reason, reason.as_str()),
        ],
        Command::Stop { id, reason, .. } => [(Field::AnswerHead, id.as_str())]
            .into_iter()
            .chain(reason.iter().map(|value| (Field::Reason, value.as_str())))
            .collect(),
        // These have no text, only words, ids, numbers and switches.
        Command::Serve {}
        | Command::ServeStop {}
        | Command::Next { .. }
        | Command::Read { .. }
        | Command::Silent { .. }
        | Command::Run { .. }
        | Command::Due { .. }
        | Command::Watch { .. }
        | Command::Result { .. }
        | Command::Why { .. }
        | Command::Verify { .. } => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn verify_lists_damage_first_and_at_most_twenty_newer_talks() {
        let listed = |count: usize, state| {
            let mut list = Unread::default();
            for n in 0..count {
                list.add(&format!("t{n}"), state);
            }
            list
        };
        let none = Unread::default;
        let answer = verified(1, listed(1, "damaged."), listed(22, "newer."), false);
        let lines: Vec<_> = answer.text.lines().collect();
        assert_eq!(answer.exit, 1);
        assert_eq!(lines.len(), 24);
        assert_eq!(
            lines[..3],
            [
                "Checked 2 talks. 1 have damage.",
                "t0: damaged.",
                "t0: newer."
            ]
        );
        assert_eq!(lines[21], "t19: newer.");
        assert_eq!(lines[22], "2 more talks of a newer hall.");
        assert_eq!(lines[23], "Keep the store for inspection. Run hall watch.");
        let clean = verified(4, none(), none(), false);
        assert_eq!(clean.exit, 0);
        assert_eq!(
            clean.text,
            "Checked 4 talks. No damage found. Run hall watch."
        );
        let pages = verified(4, none(), none(), true);
        assert_eq!(pages.exit, 1);
        assert!(
            pages
                .text
                .contains("\nThe store has damaged pages or indexes.\n")
        );
    }
    #[tokio::test]
    async fn verify_distinguishes_an_unknown_talk_from_orphaned_rows() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let owner = rustix::process::geteuid().as_raw();
        let (writer, thread) = writer::start_for_test(
            dir.path().to_path_buf(),
            owner,
            writer::Clock::default(),
            writer::free_space,
            writer::Hooks::default(),
        )
        .unwrap();
        let dispatch = Dispatch::new(writer.clone(), dir.path().to_path_buf(), owner);
        let id = TalkId::parse("tmissing").unwrap();
        let missing = dispatch.verify(Some(id.clone())).await.unwrap();
        assert_eq!(missing.exit, 1);
        assert_eq!(missing.text, "No such talk. Run hall watch.");
        let db = rusqlite::Connection::open(dir.path().join("hall.db")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=OFF; INSERT INTO body VALUES ('tmissing', 1, zeroblob(32), 'An orphaned line.');").unwrap();
        for select in [Some(id), None] {
            let damaged = dispatch.verify(select).await.unwrap();
            assert_eq!(damaged.exit, 1);
            assert!(damaged.text.contains("tmissing: damaged."));
        }
        writer.shutdown();
        thread.join().unwrap().unwrap();
    }

    #[tokio::test]
    async fn verify_releases_its_slots_when_the_peer_leaves_or_the_hall_drains() {
        use super::super::{Life, Server, connection};
        use crate::wire::{self, Greeting, Hello, Lines};
        use std::sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        };
        use tokio::{io::BufReader, net::UnixStream, time::timeout};

        for drains in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
            let owner = rustix::process::geteuid().as_raw();
            let (writer, thread) = writer::start_for_test(
                dir.path().to_path_buf(),
                owner,
                writer::Clock::default(),
                writer::free_space,
                writer::Hooks::default(),
            )
            .unwrap();
            let mut dispatch = Dispatch::new(writer.clone(), dir.path().to_path_buf(), owner);
            let (entered, began) = tokio::sync::oneshot::channel();
            let entered = Mutex::new(Some(entered));
            let (release, proceed) = mpsc::sync_channel(1);
            let proceed = Mutex::new(proceed);
            let steps = Arc::new(AtomicUsize::new(0));
            let calls = steps.clone();
            dispatch.verify_probe = Some(Arc::new(move || {
                if calls.fetch_add(1, Ordering::Relaxed) == 0 {
                    entered.lock().unwrap().take().unwrap().send(()).unwrap();
                    proceed
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap();
                }
            }));

            let server = Arc::new(Server::new(dispatch.clone(), owner));
            let (client, peer) = UnixStream::pair().unwrap();
            let state = server.clone();
            let task = tokio::spawn(async move { connection(peer, &state, false).await });
            let (read, mut write) = client.into_split();
            let mut reader = Lines::new(BufReader::new(read));
            timeout(Duration::from_secs(4), async {
                let greeting = reader.read::<Greeting>().await.unwrap().unwrap();
                wire::write(
                    &mut write,
                    &Hello {
                        protocol: greeting.protocol,
                        stop: None,
                    },
                )
                .await
                .unwrap();
                wire::write(
                    &mut write,
                    &wire::Request {
                        door: Source::Agent,
                        call: Command::Verify { talk: None },
                    },
                )
                .await
                .unwrap();
                began.await.unwrap();
                assert!(matches!(
                    dispatch.verify(None).await,
                    Err(Refused::Writer(writer::Error::Busy))
                ));
                if drains {
                    server.life.send_replace(Life::Draining);
                } else {
                    drop(reader);
                    drop(write);
                }
                task.await.unwrap();
                release.send(()).unwrap();
                let permits = dispatch
                    .readers
                    .clone()
                    .acquire_many_owned(8)
                    .await
                    .unwrap();
                assert_eq!(steps.load(Ordering::Relaxed), 1);
                assert_eq!(dispatch.verify_slot.available_permits(), 1);
                drop(permits);
            })
            .await
            .unwrap();
            writer.shutdown();
            thread.join().unwrap().unwrap();
        }
    }

    #[test]
    fn a_ninth_reader_is_refused_and_slots_are_reused() {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))
            .unwrap_or_else(|error| panic!("{error}"));

        let owner = rustix::process::geteuid().as_raw();
        let (writer, join) = writer::start_for_test(
            dir.path().to_path_buf(),
            owner,
            writer::Clock::default(),
            writer::free_space,
            writer::Hooks::default(),
        )
        .unwrap_or_else(|error| panic!("{error}"));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap_or_else(|error| panic!("{error}"));
        runtime.block_on(async {
            let dispatch = Dispatch::new(writer.clone(), dir.path().to_path_buf(), owner);
            let (entered, mut running) = tokio::sync::mpsc::channel(8);
            let mut jobs = Vec::new();
            for _ in 0..8 {
                let dispatch = dispatch.clone();
                let entered = entered.clone();
                let (release, wait) = mpsc::channel();
                let job = tokio::spawn(async move {
                    dispatch
                        .read(move |_| {
                            entered
                                .blocking_send(())
                                .map_err(|_| writer::Error::Offline)?;
                            wait.recv_timeout(Duration::from_secs(4))
                                .map_err(|_| writer::Error::Offline)?;
                            Ok(())
                        })
                        .await
                });
                jobs.push((release, job));
            }
            for _ in 0..8 {
                assert!(
                    tokio::time::timeout(Duration::from_secs(2), running.recv())
                        .await
                        .is_ok_and(|event| event.is_some())
                );
            }
            assert!(matches!(
                dispatch.verify(None).await,
                Err(Refused::Writer(writer::Error::Busy))
            ));
            for (release, job) in jobs {
                assert!(release.send(()).is_ok());
                assert!(
                    tokio::time::timeout(Duration::from_secs(4), job)
                        .await
                        .is_ok_and(|reply| reply.is_ok_and(|reply| reply.is_ok()))
                );
            }
            assert!(dispatch.verify(None).await.is_ok());
        });
        writer.shutdown();
        assert!(join.join().is_ok_and(|result| result.is_ok()));
    }
}
