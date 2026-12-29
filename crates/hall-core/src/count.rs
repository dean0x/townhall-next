//! The count uses only ballots in force at a saved close.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::entry::EntryNo;
use crate::text::{Join, OptionId};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Points {
    pub option: OptionId,
    pub sum: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Tally {
    pub counted: Vec<EntryNo>,
    pub points: Vec<Points>,
    pub top: Vec<OptionId>,
    pub against: Option<Against>,
    /// Only a vote for a number has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spread: Option<Spread>,
}

/// The numbers of a vote. Each value is the number of a ballot.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Spread {
    pub lowest: u64,
    /// The ends of the numbers that stay without a quarter of the ballots at each end.
    pub half: (u64, u64),
    /// The two numbers in the middle. An odd count has the same number two times.
    pub middle: (u64, u64),
    pub highest: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Against {
    pub option: OptionId,
    pub ballots: Vec<EntryNo>,
    pub fact: Option<EntryNo>,
}

#[derive(Clone, Copy)]
pub struct Ballot<'a> {
    pub id: EntryNo,
    pub scores: &'a BTreeMap<OptionId, i16>,
    pub because: &'a [EntryNo],
}

/// Add the points of each option. With `has_top`, the options with the most points lead.
pub fn tally(options: &[OptionId], ballots: &[Ballot<'_>], has_top: bool) -> Tally {
    let points = options
        .iter()
        .map(|&option| Points {
            option,
            sum: ballots
                .iter()
                .filter_map(|b| b.scores.get(&option))
                .map(|&v| i64::from(v))
                .sum(),
        })
        .collect::<Vec<_>>();
    let top: Vec<_> = if has_top && !ballots.is_empty() {
        points
            .iter()
            .map(|p| p.sum)
            .max()
            .into_iter()
            .flat_map(|best| {
                points
                    .iter()
                    .filter(move |p| p.sum == best)
                    .map(|p| p.option)
            })
            .collect()
    } else {
        Vec::new()
    };
    let against = match top.as_slice() {
        [winner] => minority(*winner, ballots),
        _ => None,
    };
    Tally {
        counted: ballots.iter().map(|b| b.id).collect(),
        points,
        top,
        against,
        spread: None,
    }
}

/// Count a vote for a number. With too few ballots there is no middle number.
pub fn median(ballots: &[(EntryNo, u64)], enough: bool) -> Tally {
    let mut values: Vec<_> = ballots.iter().map(|&(_, value)| value).collect();
    values.sort_unstable();
    Tally {
        counted: ballots.iter().map(|&(id, _)| id).collect(),
        points: Vec::new(),
        top: Vec::new(),
        against: None,
        spread: if enough { spread(&values) } else { None },
    }
}

fn spread(sorted: &[u64]) -> Option<Spread> {
    // The numbers at the same distance from both ends.
    let pair = |from_end: usize| {
        let high = sorted.len().checked_sub(from_end + 1)?;
        Some((*sorted.get(from_end)?, *sorted.get(high)?))
    };
    let (lowest, highest) = pair(0)?;
    Some(Spread {
        lowest,
        half: pair(sorted.len() / 4)?,
        middle: pair((sorted.len() - 1) / 2)?,
        highest,
    })
}

/// Points of one ballot that differ by this much speak against a join.
const APART: i16 = 3;

/// One line of a count that takes some options as one.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct JoinedLine {
    pub options: Vec<OptionId>,
    /// Each ballot counts with the most points that it gives to one of the options.
    pub sum: i64,
    /// The ballots that give the options points that differ by 3 or more.
    pub apart: usize,
}

/// Count again with the joins of a reader, best first. The caller gives each option one time.
pub fn join(
    options: impl Iterator<Item = OptionId>,
    ballots: &[&BTreeMap<OptionId, i16>],
    joins: &[Join],
) -> Vec<JoinedLine> {
    let is_joined = |option: &OptionId| joins.iter().any(|join| join.options().contains(option));
    let alone = options
        .filter(|option| !is_joined(option))
        .map(|option| vec![option]);
    let groups = joins
        .iter()
        .map(|join| join.options().to_vec())
        .chain(alone);
    let mut lines: Vec<_> = groups
        .map(|options| {
            let mut line = JoinedLine {
                options,
                sum: 0,
                apart: 0,
            };
            for ballot in ballots {
                let points = || line.options.iter().filter_map(|option| ballot.get(option));
                if let (Some(&low), Some(&high)) = (points().min(), points().max()) {
                    line.sum += i64::from(high);
                    line.apart += usize::from(high - low >= APART);
                }
            }
            line
        })
        .collect();
    lines.sort_by(|a, b| b.sum.cmp(&a.sum).then_with(|| a.options.cmp(&b.options)));
    lines
}

/// Options that the ballots name as the same.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Agreed {
    pub join: Join,
    /// The ballots that name the pair with the fewest of them.
    pub ballots: usize,
}

/// A pair is the same if more than half of the ballots name it, and at least 2 do. Two groups
/// become one only if each pair between them is the same, so no chain joins. The pairs that the most
/// ballots name come first, then the order of the letters.
pub fn agreed(ballots: &[&[Join]]) -> Vec<Agreed> {
    let mut named = BTreeMap::new();
    for ballot in ballots {
        // A ballot counts one time for a pair.
        let own: BTreeSet<_> = ballot
            .iter()
            .flat_map(|join| pairs(join.options()))
            .collect();
        for pair in own {
            *named.entry(pair).or_insert(0usize) += 1;
        }
    }
    named.retain(|_, &mut n| n >= 2 && n * 2 > ballots.len());
    let mut order: Vec<_> = named.iter().map(|(&pair, &n)| (pair, n)).collect();
    order.sort_by_key(|&(pair, n)| (std::cmp::Reverse(n), pair));
    let mut groups: Vec<Vec<OptionId>> = Vec::new();
    let weakest = |group: &[OptionId]| pairs(group).map(|pair| named.get(&pair).copied()).min();
    for ((a, b), _) in order {
        let take = |groups: &mut Vec<Vec<OptionId>>, letter| {
            let found = groups.iter().position(|group| group.contains(&letter));
            found.map_or_else(|| vec![letter], |at| groups.swap_remove(at))
        };
        let left = take(&mut groups, a);
        if left.contains(&b) {
            groups.push(left);
            continue;
        }
        let right = take(&mut groups, b);
        let mut both = [left.as_slice(), &right].concat();
        both.sort_unstable();
        // A pair with no agreement has no number, and no number is the least.
        if weakest(&both).flatten().is_some() {
            groups.push(both);
        } else {
            groups.extend([left, right]);
        }
    }
    groups.sort_unstable();
    groups
        .into_iter()
        .filter_map(|group| {
            let ballots = weakest(&group).flatten()?;
            Some(Agreed {
                join: Join::new(group)?,
                ballots,
            })
        })
        .collect()
}

/// Each pair of a sorted list, the lower option first.
fn pairs(options: &[OptionId]) -> impl Iterator<Item = (OptionId, OptionId)> + '_ {
    options
        .iter()
        .enumerate()
        .flat_map(|(at, &a)| options.iter().skip(at + 1).map(move |&b| (a, b)))
}

fn preference(ballot: Ballot<'_>) -> Option<OptionId> {
    ballot
        .scores
        .iter()
        .max_by_key(|&(option, points)| (points, std::cmp::Reverse(option)))
        .map(|(&option, _)| option)
}

pub(crate) fn most_named(ids: impl Iterator<Item = EntryNo>) -> Option<(EntryNo, usize)> {
    let mut marks = BTreeMap::new();
    for id in ids {
        *marks.entry(id).or_insert(0usize) += 1;
    }
    marks
        .into_iter()
        .max_by_key(|&(id, count)| (count, std::cmp::Reverse(id)))
}

fn minority(winner: OptionId, ballots: &[Ballot<'_>]) -> Option<Against> {
    let mut groups: BTreeMap<OptionId, Vec<Ballot<'_>>> = BTreeMap::new();
    for &ballot in ballots {
        if let Some(option) = preference(ballot)
            && ballot.scores.get(&option) > ballot.scores.get(&winner)
        {
            groups.entry(option).or_default().push(ballot);
        }
    }
    let (option, group) = groups
        .into_iter()
        .max_by_key(|(option, group)| (group.len(), std::cmp::Reverse(*option)))?;
    let fact = most_named(
        group
            .iter()
            .flat_map(|ballot| ballot.because.iter().copied()),
    )
    .map(|(id, _)| id);
    Some(Against {
        option,
        ballots: group.iter().map(|b| b.id).collect(),
        fact,
    })
}
