//! Lots and deals use fixed features, not the text of a fact.

use std::collections::{BTreeMap, BTreeSet};

use crate::entry::{EntryNo, SeatId};

pub const FACTS_PER_CARD: usize = 36;
/// Up to this number of seats, each seat reads every fact.
pub const ALL_FACTS_UP_TO: usize = 12;
const COMMON: usize = 7;

pub fn lot<T: Copy + Ord>(
    key: &[u8; 32],
    domain: &[u8],
    ids: impl IntoIterator<Item = T>,
    number: impl Fn(T) -> u64,
) -> Vec<T> {
    let mut ranked = ids
        .into_iter()
        .map(|id| {
            let mut h = blake3::Hasher::new_keyed(key);
            h.update(domain);
            h.update(&number(id).to_le_bytes());
            (*h.finalize().as_bytes(), id)
        })
        .collect::<Vec<_>>();
    ranked.sort_unstable();
    ranked.into_iter().map(|(_, id)| id).collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Fact {
    pub id: EntryNo,
    pub author: SeatId,
    pub joined: EntryNo,
}

/// The facts that each member of the group reads. The lot alone chooses them.
pub(crate) fn common(facts: &[Fact], ordered: &[EntryNo], group: &[SeatId]) -> Vec<EntryNo> {
    let by_id: BTreeMap<_, _> = facts
        .iter()
        .filter(|f| !group.contains(&f.author))
        .map(|f| (f.id, f))
        .collect();
    let mut seen = BTreeSet::new();
    ordered
        .iter()
        .copied()
        .filter(|id| by_id.get(id).is_some_and(|f| seen.insert(f.joined)))
        .take(COMMON)
        .collect()
}

pub(crate) fn deal(
    facts: &[Fact],
    ordered: &[EntryNo],
    readers: &[SeatId],
    seats: usize,
    common: Option<&[EntryNo]>,
    named: &[EntryNo],
) -> BTreeMap<SeatId, Vec<EntryNo>> {
    let by_id: BTreeMap<_, _> = facts.iter().map(|f| (f.id, f)).collect();
    if seats <= ALL_FACTS_UP_TO {
        return readers
            .iter()
            .map(|&seat| (seat, ordered.to_vec()))
            .collect();
    }
    let mut cards: BTreeMap<_, _> = readers.iter().map(|&seat| (seat, Vec::new())).collect();
    let mut groups: BTreeMap<_, BTreeSet<_>> = readers
        .iter()
        .map(|&seat| (seat, BTreeSet::new()))
        .collect();
    let mut loads: BTreeMap<EntryNo, usize> = BTreeMap::new();
    for &seat in readers {
        for &id in named.iter().chain(common.into_iter().flatten()) {
            if let Some(f) = by_id.get(&id)
                && (named.contains(&id) || f.author != seat)
                && let (Some(card), Some(seen)) = (cards.get_mut(&seat), groups.get_mut(&seat))
                && card.len() < FACTS_PER_CARD
                && seen.insert(f.joined)
            {
                card.push(id);
                *loads.entry(f.joined).or_default() += 1;
            }
        }
    }
    if common.is_some() {
        let mut covered: BTreeSet<_> = loads.keys().copied().collect();
        for id in ordered
            .iter()
            .filter(|id| by_id.get(id).is_some_and(|f| readers.contains(&f.author)))
            .chain(ordered)
        {
            let Some(f) = by_id.get(id) else { continue };
            if covered.contains(&f.joined) {
                continue;
            }
            let seat = readers
                .iter()
                .copied()
                .filter(|&s| s != f.author)
                .filter_map(|s| cards.get(&s).map(|card| (card.len(), s)))
                .min();
            if let Some((len, seat)) = seat
                && len < FACTS_PER_CARD
                && let (Some(card), Some(seen)) = (cards.get_mut(&seat), groups.get_mut(&seat))
            {
                card.push(*id);
                seen.insert(f.joined);
                covered.insert(f.joined);
                *loads.entry(f.joined).or_default() += 1;
            }
        }
    }
    for &seat in readers {
        if let (Some(card), Some(seen)) = (cards.get_mut(&seat), groups.get_mut(&seat)) {
            let mut pool = ordered
                .iter()
                .filter_map(|id| by_id.get(id).copied())
                .filter(|f| f.author != seat)
                .collect::<Vec<_>>();
            pool.sort_by_cached_key(|f| loads.get(&f.joined).copied().unwrap_or_default());
            for f in pool {
                if card.len() == FACTS_PER_CARD {
                    break;
                }
                if seen.insert(f.joined) {
                    card.push(f.id);
                    *loads.entry(f.joined).or_default() += 1;
                }
            }
        }
    }
    cards
}

#[cfg(test)]
mod tests {
    use super::{EntryNo, Fact, SeatId, common};

    fn entry(n: u64) -> EntryNo {
        let Some(id) = EntryNo::new(n) else {
            panic!("Invalid entry number")
        };
        id
    }

    #[test]
    fn common_facts_follow_the_lot_and_skip_equal_facts_and_facts_of_the_group() {
        let (Some(member), Some(other)) = (SeatId::new(1), SeatId::new(2)) else {
            panic!("Invalid seat")
        };
        // The second fact is of a member. The fifth fact is equal to the first one.
        let facts: Vec<_> = (1..=11)
            .map(|n| Fact {
                id: entry(n),
                author: if n == 2 { member } else { other },
                joined: entry(if n == 5 { 1 } else { n }),
            })
            .collect();
        let ordered = [11, 5, 2, 9, 1, 3, 10, 4, 8, 7, 6].map(entry);
        assert_eq!(
            common(&facts, &ordered, &[member]),
            [11, 5, 9, 3, 10, 4, 8].map(entry)
        );
    }
}
