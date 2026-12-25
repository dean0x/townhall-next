//! Lots and deals use fixed features, not the text of a fact.

use std::collections::{BTreeMap, BTreeSet};

use crate::entry::{EntryNo, SeatId};

pub const FACTS_PER_CARD: usize = 36;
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
    pub marks: usize,
    pub by_top: [usize; 3],
}

pub(crate) fn common(facts: &[Fact], ordered: &[EntryNo], group: &[SeatId]) -> Vec<EntryNo> {
    let by_id: BTreeMap<_, _> = facts
        .iter()
        .filter(|f| !group.contains(&f.author))
        .map(|f| (f.id, f))
        .collect();
    let mut chosen = BTreeSet::new();
    let mut groups = BTreeSet::new();
    for rank in 0..5 {
        let mark = |f: &Fact| if rank < 3 { f.by_top[rank] } else { f.marks };
        if let Some(best) = ordered
            .iter()
            .filter_map(|id| by_id.get(id).copied())
            .filter(|f| !groups.contains(&f.joined) && mark(f) > 0)
            .fold(None::<&Fact>, |best, f| {
                if best.is_none_or(|old| mark(f) > mark(old)) {
                    Some(f)
                } else {
                    best
                }
            })
        {
            chosen.insert(best.id);
            groups.insert(best.joined);
        }
    }
    for &id in ordered {
        if chosen.len() == COMMON {
            break;
        }
        if let Some(fact) = by_id.get(&id)
            && groups.insert(fact.joined)
        {
            chosen.insert(id);
        }
    }
    ordered
        .iter()
        .copied()
        .filter(|id| chosen.contains(id))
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
    if seats <= 12 {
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
            pool.sort_by_key(|f| loads.get(&f.joined).copied().unwrap_or_default());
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
    fn common_facts_follow_supporter_marks_then_total_marks_then_lot() {
        let (Some(member), Some(other)) = (SeatId::new(1), SeatId::new(2)) else {
            panic!("Invalid seat")
        };
        let ordered: Vec<_> = (1..=11).map(entry).collect();
        let stats = [
            (0, [0, 0, 0]),
            (0, [0, 0, 0]),
            (0, [0, 0, 0]),
            (99, [33, 33, 33]),
            (4, [4, 0, 0]),
            (3, [3, 0, 0]),
            (4, [0, 4, 0]),
            (4, [0, 0, 4]),
            (12, [0, 0, 0]),
            (8, [0, 0, 0]),
            (8, [0, 0, 0]),
        ];
        let facts: Vec<_> = ordered
            .iter()
            .zip(stats)
            .map(|(&id, (marks, by_top))| Fact {
                id,
                author: if id == entry(4) { member } else { other },
                joined: id,
                marks,
                by_top,
            })
            .collect();
        assert_eq!(
            common(&facts, &ordered, &[member]),
            [1, 2, 5, 7, 8, 9, 10].map(entry)
        );
    }
}
