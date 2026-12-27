//! The rules that each built-in format keeps, and the numbers that `open` can take.
//! The parser and the replay never ask this file, so a saved talk always loads.

use std::collections::BTreeSet;
use std::fmt;

use crate::format::{
    Count, Effect, Form, Format, Maximum, Need, ResultList, Role, Say, Scope, Step, StepKind,
};
use crate::pick::{ALL_FACTS_UP_TO, FACTS_PER_CARD};

const MOST_ITEMS: usize = 40;
const MOST_OPTIONS: usize = 12;
const OPTION_CHARS: usize = 400;
const MOST_WIDTH: u16 = 50;
const MOST_IN_DISCUSSION: u16 = 14;
const CARD_CHARS: usize = 40_000;
/// The title and the mark of one text.
const TITLE_CHARS: usize = 50;
/// The question, the brief, the first vote of the seat and the answer form. Orders come on top.
const FRAME_CHARS: usize = 3_000;

/// A rule that a format breaks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Problem {
    /// A step uses a kind before a round makes it.
    KindTooEarly,
    /// The votes are about two kinds, or two steps or a discussion make the kind.
    Items,
    /// The counted vote is not the last step before the ruling, or it differs from the first one.
    CountedVote,
    /// The count does not fit the form of the counted vote.
    Count,
    /// A round has no rule or two rules, or a rule is for a round that never comes.
    Rounds,
    /// A step goes back to another step.
    Again,
    /// An answer does not come in the round after its target, or its number is not `debts`.
    Answers,
    /// A step without an answer can pass as a success.
    NoNeed,
    /// The ruling is not the last step, or its role is not `[0, 1]`.
    Ruling,
    /// Not exactly one role has many seats, or a role has no step.
    Roles,
    /// Too many seats discuss.
    Discussion,
    /// The collect steps make two kinds of material.
    Material,
    /// No rule feeds a list of the result.
    Lists,
    TooManyItems,
    CardTooLong,
    /// A step shows or names a kind of a vote, and this would break the seal.
    VoteNamed,
}

pub fn check(format: &Format) -> Vec<Problem> {
    [
        (Problem::KindTooEarly, uses_kind_too_early(format)),
        (Problem::Items, has_wrong_items(format)),
        (Problem::CountedVote, has_wrong_counted_vote(format)),
        (Problem::Count, has_wrong_count(format)),
        (Problem::Rounds, has_wrong_rounds(format)),
        (Problem::Again, goes_back(format)),
        (Problem::Answers, has_wrong_answers(format)),
        (Problem::NoNeed, needs_nothing(format)),
        (Problem::Ruling, has_wrong_ruling(format)),
        (Problem::Roles, has_wrong_roles(format)),
        (Problem::Discussion, has_large_discussion(format)),
        (Problem::Material, material(format).len() > 1),
        (Problem::Lists, has_empty_list(format)),
        (Problem::TooManyItems, has_too_many_items(format)),
        (Problem::CardTooLong, has_long_card(format)),
        (Problem::VoteNamed, names_vote(format)),
    ]
    .into_iter()
    .filter_map(|(problem, is_broken)| is_broken.then_some(problem))
    .collect()
}

/// The numbers of one `open`.
#[derive(Clone, Copy, Debug)]
pub struct Numbers {
    pub seats: u16,
    pub width: u16,
    pub options: usize,
    /// Equal options count as one.
    pub distinct: usize,
    pub ruling: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenFault {
    Seats { low: u16, high: u16 },
    Width,
    NoRuling,
    NoOptions,
    FewOptions,
    ManyOptions { seats: u16, most: usize },
    Need { seats: u16 },
    Items { seats: u16, items: usize },
}

impl fmt::Display for OpenFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Seats { low, high } => write!(
                f,
                "This format takes {low} to {high} seats. Run hall open again with a number from {low} to {high} after --seats."
            ),
            Self::Width => write!(
                f,
                "The width is a number from 1 to {MOST_WIDTH}. Run hall open again with such a number after --width."
            ),
            Self::NoRuling => {
                f.write_str("This format has no ruling. Run hall open again without --ruling.")
            }
            Self::NoOptions => {
                f.write_str("This format takes no options. Run hall open again without --option.")
            }
            Self::FewOptions => f.write_str(
                "This format needs at least 2 different options. Run hall open again with one --option for each.",
            ),
            Self::ManyOptions { seats, most } => write!(
                f,
                "With {seats} seats, this format takes at most {most} options. Run hall open again with fewer."
            ),
            Self::Need { seats } => write!(
                f,
                "With {seats} seats, a step of this format can not get the answers that it needs. Run hall open again with more seats."
            ),
            Self::Items { seats, items } => write!(
                f,
                "With {seats} seats, a vote can have {items} texts to compare. The limit is {MOST_ITEMS}. Run hall open again with fewer seats."
            ),
        }
    }
}

/// Check the numbers of a new talk against its format.
pub fn open(format: &Format, numbers: &Numbers) -> Result<(), OpenFault> {
    let &Numbers {
        seats,
        width,
        options,
        distinct,
        ruling,
    } = numbers;
    let (low, high) = seat_range(format);
    if !(low..=high).contains(&seats) {
        return Err(OpenFault::Seats { low, high });
    }
    if !(1..=MOST_WIDTH).contains(&width) {
        return Err(OpenFault::Width);
    }
    if ruling && !format.steps().iter().any(is_ruling) {
        return Err(OpenFault::NoRuling);
    }
    let (least, most) = option_range(format, seats);
    if options > 0 && most == 0 {
        return Err(OpenFault::NoOptions);
    }
    if distinct < least {
        return Err(OpenFault::FewOptions);
    }
    if options > MOST_OPTIONS || distinct > most {
        return Err(OpenFault::ManyOptions { seats, most });
    }
    let items = items(format, seats, distinct).ok_or(OpenFault::Need { seats })?;
    let has_enough = |step: &Step| {
        asked(format, step, seats, distinct).is_some_and(|asked| {
            // Given options count for the need of the step that collects more of them.
            let answers = if step.close.given {
                items
            } else {
                usize::from(asked)
            };
            answers >= usize::from(step.close.need.required(asked))
        })
    };
    if !format
        .steps()
        .iter()
        .all(|step| is_ruling(step) || has_enough(step))
    {
        return Err(OpenFault::Need { seats });
    }
    if items > MOST_ITEMS {
        return Err(OpenFault::Items { seats, items });
    }
    Ok(())
}

fn uses_kind_too_early(format: &Format) -> bool {
    let is_open = |kind: &str| makers(format, kind).next().is_none();
    format.steps().iter().enumerate().any(|(index, step)| {
        let is_before =
            |kind: &str| is_open(kind) || makers(format, kind).any(|(maker, _)| maker < index);
        // A discussion shows its own texts in a later round, and given items are there at once.
        let shows_own = step.kind == StepKind::Discuss || step.close.given;
        let shows_early = step.show.iter().flatten().any(|kind| {
            !is_before(kind) && !(shows_own && step.say.iter().any(|say| say.kind == *kind))
        });
        shows_early
            || step.say.iter().any(|say| {
                let is_in_earlier_round = |kind: &str| {
                    step.say.iter().any(|other| {
                        other.kind == kind && other.lap.unwrap_or(1) < say.lap.unwrap_or(1)
                    })
                };
                named(say).any(|kind| !is_before(kind) && !is_in_earlier_round(kind))
            })
    })
}

fn has_wrong_items(format: &Format) -> bool {
    let item = item(format);
    let has_other = format
        .steps()
        .iter()
        .flat_map(|step| &step.say)
        .filter_map(|say| say.form.on())
        .any(|on| Some(on) != item);
    let makers: BTreeSet<_> = item
        .into_iter()
        .flat_map(|kind| makers(format, kind))
        .map(|(index, _)| index)
        .collect();
    has_other
        || makers.len() > 1
        || makers
            .iter()
            .filter_map(|&index| format.steps().get(index))
            .any(|step| step.kind == StepKind::Discuss)
}

fn has_wrong_counted_vote(format: &Format) -> bool {
    let result = format.result();
    let is_followed = format
        .steps()
        .iter()
        .skip(result.counted + 1)
        .any(|step| !is_ruling(step));
    let differs = result.first.is_some_and(|first| {
        let first = format.steps().get(first).and_then(|step| step.say.first());
        first
            .zip(counted_rule(format))
            .is_none_or(|(first, last)| !is_same_vote(first, last))
    });
    is_followed || differs
}

/// `has_wrong_items` compares what the votes are about.
fn is_same_vote(a: &Say, b: &Say) -> bool {
    a.kind == b.kind
        && match (&a.form, &b.form) {
            (Form::Score { range, .. }, Form::Score { range: other, .. }) => range == other,
            (Form::Number { .. }, Form::Number { .. }) => true,
            _ => false,
        }
}

fn has_wrong_count(format: &Format) -> bool {
    !matches!(
        (
            format.result().count,
            counted_rule(format).map(|say| &say.form)
        ),
        (Count::Points | Count::Each, Some(Form::Score { .. }))
            | (Count::Median, Some(Form::Number { .. }))
    )
}

fn has_wrong_rounds(format: &Format) -> bool {
    format.steps().iter().any(|step| {
        let rounds = rounds(format, step);
        (1..=rounds).any(|round| rules(step, round).count() != 1)
            || step
                .say
                .iter()
                .any(|say| say.lap.is_some_and(|lap| lap > rounds))
    })
}

fn goes_back(format: &Format) -> bool {
    format
        .steps()
        .iter()
        .any(|step| step.again.as_ref().is_some_and(|name| *name != step.name))
}

fn has_wrong_answers(format: &Format) -> bool {
    let mut before: Option<(&Step, u16)> = None;
    for step in format.steps() {
        for round in 1..=rounds(format, step) {
            let is_wrong = rules(step, round).any(|say| match &say.form {
                Form::Text {
                    to: Some(to),
                    effect: Effect::Answer,
                    ..
                } => {
                    say.max != Maximum::Debts
                        || !before.is_some_and(|(step, round)| {
                            rules(step, round).any(|target| target.kind == *to)
                        })
                }
                _ => false,
            });
            if is_wrong {
                return true;
            }
            before = Some((step, round));
        }
    }
    false
}

fn needs_nothing(format: &Format) -> bool {
    format
        .steps()
        .iter()
        .any(|step| step.kind != StepKind::Discuss && step.close.need == Need::Fixed(0))
}

fn has_wrong_ruling(format: &Format) -> bool {
    let last = format.steps().last();
    format.steps().iter().any(|step| {
        let is_role = role(format, step).is_some_and(is_ruling_role);
        is_ruling(step) != is_role || (is_ruling(step) && last != Some(step))
    })
}

fn has_wrong_roles(format: &Format) -> bool {
    let roles = || format.roles().values();
    let rulings = roles().filter(|role| is_ruling_role(role)).count();
    let single = usize::from(single_seats(format));
    let many = format.roles().len().saturating_sub(rulings + single);
    let has_step = |name: &String| format.steps().iter().any(|step| step.who.role == *name);
    // Two ruling roles also need two rulings, and only one step can be the last.
    many != 1 || single > 1 || !format.roles().keys().all(has_step)
}

fn has_large_discussion(format: &Format) -> bool {
    all_seats(format).any(|seats| {
        format
            .steps()
            .iter()
            .filter(|step| step.kind == StepKind::Discuss)
            .any(|step| asked(format, step, seats, 0).is_none_or(|n| n > MOST_IN_DISCUSSION))
    })
}

fn has_empty_list(format: &Format) -> bool {
    format.result().lists.iter().any(|list| match list {
        ResultList::Against => format.result().count != Count::Points,
        ResultList::OpenObjections => {
            !format.steps().iter().flat_map(|step| &step.say).any(|say| {
                matches!(
                    say.form,
                    Form::Text {
                        effect: Effect::Answer,
                        ..
                    }
                )
            })
        }
        ResultList::FactsNotShown => material(format).is_empty(),
    })
}

fn has_too_many_items(format: &Format) -> bool {
    all_seats(format).any(|seats| most_items(format, seats).is_none_or(|n| n > MOST_ITEMS))
}

fn has_long_card(format: &Format) -> bool {
    all_seats(format).any(|seats| {
        format
            .steps()
            .iter()
            .any(|step| card_chars(format, step, seats).is_none_or(|n| n > CARD_CHARS))
    })
}

fn names_vote(format: &Format) -> bool {
    let is_vote = |kind: &str| {
        makers(format, kind)
            .filter_map(|(index, _)| format.steps().get(index))
            .any(|step| step.kind == StepKind::Vote)
    };
    format.steps().iter().any(|step| {
        step.show.iter().flatten().any(|kind| is_vote(kind))
            || step.say.iter().flat_map(named).any(is_vote)
    })
}

/// Each rule that makes a kind, with the index of its step.
fn makers<'a>(format: &'a Format, kind: &str) -> impl Iterator<Item = (usize, &'a Say)> {
    format
        .steps()
        .iter()
        .enumerate()
        .flat_map(|(index, step)| step.say.iter().map(move |say| (index, say)))
        .filter(move |(_, say)| say.kind == kind)
}

/// The kinds that an answer names.
fn named(say: &Say) -> impl Iterator<Item = &str> {
    let to = match &say.form {
        Form::Text { to, .. } => to.as_deref(),
        Form::Score { .. } | Form::Pick { .. } | Form::Number { .. } => None,
    };
    let because = say.because.as_ref().map(|because| because.kind.as_str());
    to.into_iter().chain(say.form.on()).chain(because)
}

fn counted_rule(format: &Format) -> Option<&Say> {
    format.steps().get(format.result().counted)?.say.first()
}

/// The kind that the counted vote is about.
fn item(format: &Format) -> Option<&str> {
    counted_rule(format)?.form.on()
}

fn material(format: &Format) -> BTreeSet<&str> {
    format
        .steps()
        .iter()
        .filter(|step| step.kind == StepKind::Collect)
        .flat_map(|step| &step.say)
        .map(|say| say.kind.as_str())
        .filter(|&kind| Some(kind) != item(format))
        .collect()
}

fn rounds(format: &Format, step: &Step) -> u16 {
    if step.again.is_some() {
        format.laps()
    } else {
        1
    }
}

fn rules(step: &Step, round: u16) -> impl Iterator<Item = &Say> {
    step.say
        .iter()
        .filter(move |say| say.lap.is_none_or(|lap| lap == round))
}

fn role<'a>(format: &'a Format, step: &Step) -> Option<&'a Role> {
    format.roles().get(&step.who.role)
}

fn is_ruling(step: &Step) -> bool {
    step.say
        .iter()
        .any(|say| matches!(say.form, Form::Pick { .. }))
}

fn is_ruling_role(role: &Role) -> bool {
    role.seats == (0, 1)
}

fn single_seats(format: &Format) -> u16 {
    format
        .roles()
        .values()
        .filter(|role| role.seats == (1, 1))
        .fold(0, |sum, _| sum + 1)
}

fn seat_range(format: &Format) -> (u16, u16) {
    format
        .roles()
        .values()
        .filter(|role| !is_ruling_role(role))
        .fold((0, 0), |(low, high), role| {
            (
                low.saturating_add(role.seats.0),
                high.saturating_add(role.seats.1),
            )
        })
}

fn all_seats(format: &Format) -> impl Iterator<Item = u16> {
    let (low, high) = seat_range(format);
    low..=high
}

/// How many seats a step asks, in a talk of `seats` seats with `given` options.
fn asked(format: &Format, step: &Step, seats: u16, given: usize) -> Option<u16> {
    let role = role(format, step)?;
    if role.seats.1 == 1 {
        return Some(1);
    }
    let many = seats.checked_sub(single_seats(format))?;
    match step.who.scope {
        Scope::All => Some(many),
        Scope::Draw(n) => Some(n.saturating_sub(u16::try_from(given).ok()?).min(many)),
        Scope::Panel => role.panel_size(many),
    }
}

/// The least and the largest number of options that `open` takes.
fn option_range(format: &Format, seats: u16) -> (usize, usize) {
    let Some(item) = item(format) else {
        return (0, 0);
    };
    let step = makers(format, item)
        .next()
        .and_then(|(index, _)| format.steps().get(index));
    match step {
        Some(step) if step.close.given => (0, MOST_OPTIONS),
        Some(_) => (0, 0),
        // Two seats defend each position, so one silent seat leaves none alone.
        None if format.steps().iter().any(|step| step.deal.is_some()) => {
            (2, MOST_OPTIONS.min(usize::from(seats) / 2))
        }
        None => (2, MOST_OPTIONS),
    }
}

fn items(format: &Format, seats: u16, given: usize) -> Option<usize> {
    let Some(item) = item(format) else {
        return Some(0);
    };
    makers(format, item).try_fold(given, |sum, (index, say)| {
        let step = format.steps().get(index)?;
        Some(sum + most_texts(say)? * usize::from(asked(format, step, seats, given)?))
    })
}

fn most_items(format: &Format, seats: u16) -> Option<usize> {
    let (least, most) = option_range(format, seats);
    (least..=most)
        .map(|given| items(format, seats, given))
        .try_fold(0, |most, n| Some(most.max(n?)))
}

fn most_texts(say: &Say) -> Option<usize> {
    match say.max {
        Maximum::Fixed(n) => Some(usize::from(n)),
        Maximum::Debts => None,
    }
}

/// The largest number of texts of a kind, and the length of one. A vote is on no card.
fn shown(format: &Format, kind: &str, seats: u16) -> Option<(usize, usize)> {
    let chars = makers(format, kind)
        .filter_map(|(_, say)| match say.form {
            Form::Text { chars, .. } => Some(usize::from(chars)),
            Form::Score { .. } | Form::Pick { .. } | Form::Number { .. } => None,
        })
        .max()
        .unwrap_or_default();
    if Some(kind) == item(format) {
        let (_, options) = option_range(format, seats);
        let given = if options > 0 { OPTION_CHARS } else { 0 };
        return Some((most_items(format, seats)?, chars.max(given)));
    }
    let count = makers(format, kind).try_fold(0_usize, |sum, (index, say)| {
        let Form::Text { to, .. } = &say.form else {
            return Some(sum);
        };
        let count = match (say.max, to) {
            (Maximum::Debts, Some(to)) if Some(to.as_str()) == item(format) => {
                most_items(format, seats)?
            }
            (Maximum::Debts, Some(to)) => fixed_texts(format, to, seats)?,
            _ => texts_of(format, index, say, seats)?,
        };
        Some(sum.saturating_add(count))
    })?;
    let is_dealt = usize::from(seats) > ALL_FACTS_UP_TO && material(format).contains(kind);
    Some((
        if is_dealt {
            count.min(FACTS_PER_CARD)
        } else {
            count
        },
        chars,
    ))
}

/// Each of these texts can get one answer. A kind that is an answer itself has no number.
fn fixed_texts(format: &Format, kind: &str, seats: u16) -> Option<usize> {
    makers(format, kind).try_fold(0_usize, |sum, (index, say)| {
        Some(sum.saturating_add(texts_of(format, index, say, seats)?))
    })
}

fn texts_of(format: &Format, index: usize, say: &Say, seats: u16) -> Option<usize> {
    let step = format.steps().get(index)?;
    let rounds = say.lap.map_or_else(|| rounds(format, step), |_| 1);
    Some(
        most_texts(say)?
            .saturating_mul(usize::from(asked(format, step, seats, 0)?))
            .saturating_mul(usize::from(rounds)),
    )
}

fn card_chars(format: &Format, step: &Step, seats: u16) -> Option<usize> {
    step.show
        .iter()
        .flatten()
        .try_fold(FRAME_CHARS, |sum, kind| {
            let (count, chars) = shown(format, kind, seats)?;
            Some(sum.saturating_add(count.saturating_mul(chars + TITLE_CHARS)))
        })
}
