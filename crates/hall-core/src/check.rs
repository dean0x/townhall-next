//! The rules that each built-in format keeps, and the numbers that `open` can take.
//! The parser and the replay never ask this file, so a saved talk always loads.

use std::collections::BTreeSet;
use std::fmt;

use crate::format::{
    Count, Form, Format, Maximum, Need, ResultList, Role, Say, Scope, Step, StepKind, Use,
};
use crate::pick::{ALL_FACTS_UP_TO, FACTS_PER_CARD};
use crate::talk::{MOST_BYTES, MOST_GROUPS, MOST_WIDTH};
use crate::text::MOST_LINES;

pub(crate) const MOST_ITEMS: usize = 40;
const MOST_OPTIONS: usize = 12;
pub(crate) const OPTION_CHARS: usize = 400;
const MOST_IN_DISCUSSION: u16 = 14;
/// With fewer seats, an objection can find no other seat in its group.
const LEAST_IN_GROUP: u16 = 3;
/// The largest card of `review`, with 78 texts of eight lines.
const CARD_CHARS: usize = 46_000;
const TITLE_CHARS: usize = 50;
/// The question, the brief, the first vote of the seat and the answer form. Orders come on top.
const FRAME_CHARS: usize = 3_000;
/// The two lines of a vote that can name the items that are the same.
const SAME_CHARS: usize = 200;

/// The bytes of the parts of a saved row, each with its comma. An entry number has six digits.
const ID_BYTES: usize = 7;
const SEAT_BYTES: usize = 6;
/// One seat of a deal or a debt without its lists, or the points of one item.
const PART_BYTES: usize = 64;
/// The names of the fields and each single value.
const ROW_BYTES: usize = 2_000;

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
        (Problem::Material, format.kinds(Use::Material).count() > 1),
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
    pub groups: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenFault {
    Seats { low: u16, high: u16 },
    Width,
    NoGroups,
    Groups,
    NoRuling,
    NoOptions,
    FewOptions,
    ManyOptions { seats: u16, most: usize },
    Need { seats: u16 },
    Items { seats: u16, items: usize },
    Rows { seats: u16 },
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
            Self::NoGroups => {
                f.write_str("This format takes no groups. Run hall open again without --groups.")
            }
            Self::Groups => write!(
                f,
                "A talk has 1 to {MOST_GROUPS} groups, with at least {LEAST_IN_GROUP} seats in each. Run hall open again with other numbers after --seats and --groups."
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
            Self::Rows { seats } => write!(
                f,
                "With {seats} seats, a step of this talk can be too long to save. Run hall open again with fewer seats."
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
        groups,
    } = numbers;
    let (low, high) = format.seat_range();
    if !(low..=high).contains(&seats) {
        return Err(OpenFault::Seats { low, high });
    }
    if !(1..=MOST_WIDTH).contains(&width) {
        return Err(OpenFault::Width);
    }
    if groups != 1 && !takes_groups(format) {
        return Err(OpenFault::NoGroups);
    }
    if !(1..=MOST_GROUPS).contains(&groups)
        || groups > 1 && (seats - format.single_seats()) / groups < LEAST_IN_GROUP
    {
        return Err(OpenFault::Groups);
    }
    if ruling && !format.steps().iter().any(Step::is_ruling) {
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
    let items = items(format, seats, distinct, groups).ok_or(OpenFault::Need { seats })?;
    let has_enough = |step: &Step| {
        let asked = format.asked(step, seats, distinct, groups);
        asked.is_some_and(|asked| {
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
        .all(|step| step.is_ruling() || has_enough(step))
    {
        return Err(OpenFault::Need { seats });
    }
    if items > MOST_ITEMS {
        return Err(OpenFault::Items { seats, items });
    }
    if row_bytes(format, numbers).is_none_or(|bytes| bytes > MOST_BYTES) {
        return Err(OpenFault::Rows { seats });
    }
    Ok(())
}

/// The bytes that the largest start, close or result row of a talk can have. The lists of a row
/// hold only entries of the present run, and each text stands at most one time in each list.
pub fn row_bytes(format: &Format, numbers: &Numbers) -> Option<usize> {
    let &Numbers {
        seats,
        options,
        distinct,
        groups,
        ..
    } = numbers;
    let items = items(format, seats, distinct, groups)?;
    let (mut texts, mut debts) = (options, 0);
    for (index, step) in format.steps().iter().enumerate() {
        for say in &step.say {
            let Form::Text { to, .. } = &say.form else {
                continue;
            };
            texts += match (say.max, to) {
                (Maximum::Fixed(_), _) => texts_of(format, index, say, seats, groups)?,
                (Maximum::Debts, Some(to)) => {
                    let answers = fixed_texts(format, to, seats, groups)?;
                    let asked = format.asked(step, seats, 0, groups)?;
                    debts += answers * (PART_BYTES + usize::from(asked) * SEAT_BYTES);
                    answers
                }
                (Maximum::Debts, None) => return None,
            };
        }
    }
    let (seats, groups) = (usize::from(seats), usize::from(groups));
    let card = if seats > ALL_FACTS_UP_TO {
        FACTS_PER_CARD
    } else {
        texts
    };
    // Each list of texts: the discussion, and for each group the lot, the named and the common ones.
    let start = (1 + 3 * groups) * texts * ID_BYTES
        + seats * (3 * SEAT_BYTES + PART_BYTES + card * ID_BYTES)
        + items * PART_BYTES
        + debts;
    // The ballots stand in the count and in the view against it.
    let tally = 2 * seats * ID_BYTES + 2 * items * PART_BYTES;
    // The counted texts, and the same ones in a list for each group of equal texts.
    let close = 3 * texts * ID_BYTES + tally + debts;
    let result = texts * ID_BYTES + 2 * tally;
    Some(ROW_BYTES + start.max(close).max(result))
}

/// Only a panel can discuss in groups. A text of a later collect step would carry the discussion of
/// a group to the others.
fn takes_groups(format: &Format) -> bool {
    let is_discuss = |step: &&Step| step.kind == StepKind::Discuss;
    let steps = || format.steps().iter();
    steps()
        .filter(is_discuss)
        .any(|step| step.who.scope == Scope::Panel)
        && !steps()
            .skip_while(|step| !is_discuss(step))
            .any(|step| step.kind == StepKind::Collect)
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
    let item = format.item();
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
        .any(|step| !step.is_ruling());
    let differs = result.first.is_some_and(|first| {
        let first = format.steps().get(first).and_then(|step| step.say.first());
        first
            .zip(format.counted_rule())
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
            format.counted_rule().map(|say| &say.form)
        ),
        // A count with a top does not show the items that a vote names as the same.
        (Count::Points, Some(Form::Score { same: false, .. }))
            | (Count::Each, Some(Form::Score { .. }))
            | (Count::Median, Some(Form::Number { .. }))
    )
}

fn has_wrong_rounds(format: &Format) -> bool {
    format.steps().iter().any(|step| {
        let rounds = format.rounds(step);
        (1..=rounds).any(|round| step.rules(round).count() != 1)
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
        for round in 1..=format.rounds(step) {
            let is_wrong = step.rules(round).any(|say| {
                say.answers().is_some_and(|to| {
                    say.max != Maximum::Debts
                        || !before.is_some_and(|(step, round)| {
                            step.rules(round).any(|target| target.kind == to)
                        })
                })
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
        let is_role = format.role(step).is_some_and(Role::is_ruling);
        step.is_ruling() != is_role || (step.is_ruling() && last != Some(step))
    })
}

fn has_wrong_roles(format: &Format) -> bool {
    let roles = || format.roles().values();
    let rulings = roles().filter(|role| role.is_ruling()).count();
    let single = usize::from(format.single_seats());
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
            .any(|step| {
                format
                    .asked(step, seats, 0, 1)
                    .is_none_or(|n| n > MOST_IN_DISCUSSION)
            })
    })
}

fn has_empty_list(format: &Format) -> bool {
    format.result().lists.iter().any(|list| match list {
        ResultList::Against => format.result().count != Count::Points,
        ResultList::OpenObjections => format.answered().next().is_none(),
        ResultList::FactsNotShown => format.kinds(Use::Material).next().is_none(),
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

fn all_seats(format: &Format) -> impl Iterator<Item = u16> {
    let (low, high) = format.seat_range();
    low..=high
}

/// The least and the largest number of options that `open` takes.
fn option_range(format: &Format, seats: u16) -> (usize, usize) {
    let Some(item) = format.item() else {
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

fn items(format: &Format, seats: u16, given: usize, groups: u16) -> Option<usize> {
    let Some(item) = format.item() else {
        return Some(0);
    };
    makers(format, item).try_fold(given, |sum, (index, say)| {
        let step = format.steps().get(index)?;
        let asked = format.asked(step, seats, given, groups)?;
        Some(sum + most_texts(say)? * usize::from(asked))
    })
}

fn most_items(format: &Format, seats: u16) -> Option<usize> {
    let (least, most) = option_range(format, seats);
    (least..=most)
        .map(|given| items(format, seats, given, 1))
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
    if Some(kind) == format.item() {
        let (_, options) = option_range(format, seats);
        let given = if options > 0 { OPTION_CHARS } else { 0 };
        return Some((most_items(format, seats)?, chars.max(given)));
    }
    let count = makers(format, kind).try_fold(0_usize, |sum, (index, say)| {
        let Form::Text { to, .. } = &say.form else {
            return Some(sum);
        };
        let count = match (say.max, to) {
            (Maximum::Debts, Some(to)) if Some(to.as_str()) == format.item() => {
                most_items(format, seats)?
            }
            (Maximum::Debts, Some(to)) => fixed_texts(format, to, seats, 1)?,
            _ => texts_of(format, index, say, seats, 1)?,
        };
        Some(sum.saturating_add(count))
    })?;
    let is_dealt =
        usize::from(seats) > ALL_FACTS_UP_TO && format.use_of(kind) == Some(Use::Material);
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
fn fixed_texts(format: &Format, kind: &str, seats: u16, groups: u16) -> Option<usize> {
    makers(format, kind).try_fold(0_usize, |sum, (index, say)| {
        Some(sum.saturating_add(texts_of(format, index, say, seats, groups)?))
    })
}

fn texts_of(format: &Format, index: usize, say: &Say, seats: u16, groups: u16) -> Option<usize> {
    let step = format.steps().get(index)?;
    let rounds = say.lap.map_or_else(|| format.rounds(step), |_| 1);
    Some(
        most_texts(say)?
            .saturating_mul(usize::from(format.asked(step, seats, 0, groups)?))
            .saturating_mul(usize::from(rounds)),
    )
}

/// The mark at the start of each line of a text, for example `e1234 s13 | ` or `e12345 s130 | `.
fn mark_chars(seats: u16) -> usize {
    if seats < 100 { 12 } else { 14 }
}

fn card_chars(format: &Format, step: &Step, seats: u16) -> Option<usize> {
    let takes_same = |say: &Say| matches!(say.form, Form::Score { same: true, .. });
    let lines = if step.say.iter().any(takes_same) {
        SAME_CHARS
    } else {
        0
    };
    step.show
        .iter()
        .flatten()
        .try_fold(FRAME_CHARS + lines, |sum, kind| {
            let (count, chars) = shown(format, kind, seats)?;
            Some(sum.saturating_add(
                count.saturating_mul(chars + TITLE_CHARS + MOST_LINES * mark_chars(seats)),
            ))
        })
}
