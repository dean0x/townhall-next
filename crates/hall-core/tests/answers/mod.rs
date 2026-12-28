//! What a seat can write in the present step of any format.

use std::time::Duration;

use hall_core::entry::{Action, EntryNo};
use hall_core::format::{Form, Maximum, Say};
use hall_core::talk::{Act, MAIN, Payload};
use hall_core::view::{Request, SeatCard, Viewer, render};

use crate::support::{KEY, Play, seat};

pub struct Words<'a> {
    /// The points for the item at this place, from 0.
    pub points: &'a dyn Fn(usize) -> u64,
    /// The number, in a vote for a number.
    pub number: u64,
    /// The text or the reason at this place, from 1, for a limit in signs.
    pub body: &'a dyn Fn(usize, u16) -> String,
    /// As many texts as the step permits, and each vote and text names as many facts. If it is
    /// false: one text that names no fact.
    pub all: bool,
}

/// Eight lines, the most that a text can have, with this many signs in all.
pub fn long_text(tag: &str, chars: u16) -> String {
    let start = format!("{tag}\n2\n3\n4\n5\n6\n7\n");
    let rest = "It is a long line. ".chars().cycle();
    let rest: String = rest.take(usize::from(chars) - start.len() - 1).collect();
    start + &rest + "."
}

pub fn seat_card(n: u16) -> SeatCard<'static> {
    SeatCard {
        seat: seat(n),
        key: &KEY,
        wait: false,
        elapsed: Duration::ZERO,
    }
}

/// The relay card of a seat, saved as shown.
pub fn read(play: &mut Play, n: u16) -> String {
    let request = Request::RelayCard(seat_card(n));
    let output = render(&play.talk, MAIN, Viewer::Seat(seat(n)), request)
        .unwrap_or_else(|err| panic!("No card for s{n}: {err}"));
    let page = output.page.unwrap_or_else(|| panic!("No page for s{n}"));
    play.show(n, page.shown.ids);
    output.text
}

/// A text of this kind that the seat can object to: of another seat, and in a debate for another
/// position.
fn other_text(play: &Play, n: u16, kind: &str) -> Option<EntryNo> {
    let (_, plan) = play.talk.current(MAIN)?;
    let side = play.talk.roster()?.sides.get(&seat(n));
    let own = plan.options.iter().find(|line| Some(&line.label) == side);
    plan.deal(play.talk.roster()?.group(seat(n)))?
        .by_seat
        .get(&seat(n))?
        .iter()
        .copied()
        .find(|&id| {
            play.talk.entry(id).is_some_and(|row| {
                let is_kind = matches!(&row.row.action, Action::Say { kind: k, key, .. }
                if k == kind && key.seat != seat(n));
                let target = match &row.row.data.value {
                    Payload::Say(Act::Text { target, .. }) => *target,
                    _ => None,
                };
                is_kind && (own.is_none() || target != own.map(|line| line.entry))
            })
        })
}

/// The answer of a seat in the present step. The seat must have read its card.
pub fn answer(play: &Play, n: u16, words: &Words<'_>) -> String {
    let (place, plan) = play
        .talk
        .current(MAIN)
        .unwrap_or_else(|| panic!("No current step"));
    let step = &play.talk.format().steps()[usize::from(place.step) - 1];
    let mut rules = step.say.iter();
    let rule = rules.find(|rule| rule.lap.is_none_or(|lap| lap == place.lap));
    let Some(Say {
        kind,
        max,
        form,
        because,
        ..
    }) = rule
    else {
        panic!("No rule for step {}", step.name)
    };
    let card = play
        .talk
        .card(MAIN, seat(n), &KEY, false)
        .unwrap_or_else(|| panic!("No card for s{n}"));
    let named: Vec<_> = because
        .iter()
        .filter(|_| words.all)
        .flat_map(|because| card.facts.iter().take(usize::from(because.max)))
        .map(ToString::to_string)
        .collect();
    let named = if named.is_empty() {
        String::new()
    } else {
        format!(" --because {}", named.join(","))
    };
    match form {
        Form::Score { reason, .. } => {
            let points: Vec<_> = plan
                .options
                .iter()
                .enumerate()
                .map(|(i, line)| format!("{}={}", line.label, (words.points)(i)))
                .collect();
            let reason = (words.body)(1, *reason);
            format!("{kind} {}{named}\n{reason}", points.join(" "))
        }
        Form::Number { reason } => {
            let reason = (words.body)(1, *reason);
            format!("{kind} {}{named}\n{reason}", words.number)
        }
        Form::Text { chars, to, .. } => {
            let targets = match (max, to) {
                (Maximum::Debts, _) => card
                    .debts
                    .iter()
                    .map(|debt| format!(" --to {}", debt.objection))
                    .collect(),
                (&Maximum::Fixed(max), to) => {
                    let target = to.as_ref().map_or_else(String::new, |to| {
                        let side = play.talk.roster().and_then(|r| r.sides.get(&seat(n)));
                        let target = match (step.deal.as_ref().and(side), other_text(play, n, to)) {
                            (Some(side), _) => side.to_string(),
                            (None, Some(id)) => id.to_string(),
                            (None, None) => "A".into(),
                        };
                        format!(" --to {target}")
                    });
                    vec![target; usize::from(if words.all { max } else { 1 })]
                }
            };
            let texts: Vec<_> = (1..)
                .zip(targets)
                .map(|(i, target)| {
                    let text = (words.body)(i, *chars);
                    // Only a text with a target or a fact has its own first line.
                    if i > 1 && target.is_empty() && named.is_empty() {
                        text
                    } else {
                        format!("{kind}{target}{named}\n{text}")
                    }
                })
                .collect();
            texts.join("\n---\n")
        }
        Form::Pick { .. } => panic!("No seat writes a ruling"),
    }
}
