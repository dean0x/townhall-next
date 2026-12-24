//! The count uses only ballots in force at a saved close.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::entry::EntryNo;
use crate::text::OptionId;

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

pub fn tally(options: &[OptionId], ballots: &[Ballot<'_>], enough: bool) -> Tally {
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
    let top: Vec<_> = if enough && !ballots.is_empty() {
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
    }
}

pub fn preference(ballot: Ballot<'_>) -> Option<OptionId> {
    ballot
        .scores
        .iter()
        .max_by_key(|&(option, points)| (points, std::cmp::Reverse(option)))
        .map(|(&option, _)| option)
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
    let mut marks = BTreeMap::new();
    for ballot in &group {
        for &fact in ballot.because {
            *marks.entry(fact).or_insert(0usize) += 1;
        }
    }
    let fact = marks
        .into_iter()
        .max_by_key(|&(id, count)| (count, std::cmp::Reverse(id)))
        .map(|(id, _)| id);
    Some(Against {
        option,
        ballots: group.iter().map(|b| b.id).collect(),
        fact,
    })
}
