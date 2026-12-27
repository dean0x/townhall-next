use hall_core::count::{Against, Ballot, Tally, tally};
use hall_core::entry::EntryNo;
use hall_core::text::OptionId;

fn entry(n: u64) -> EntryNo {
    let Some(id) = EntryNo::new(n) else {
        panic!("Invalid entry number")
    };
    id
}

fn option(letter: &str) -> OptionId {
    let Some(id) = OptionId::parse(letter) else {
        panic!("Invalid option letter")
    };
    id
}

fn count<const N: usize>(letters: [&str; N], votes: &[([i16; N], &[EntryNo])]) -> Tally {
    let options = letters.map(option);
    let scores: Vec<_> = votes
        .iter()
        .map(|(scores, _)| options.into_iter().zip(*scores).collect())
        .collect();
    let ballots: Vec<_> = (1..)
        .zip(scores.iter().zip(votes))
        .map(|(n, (scores, (_, because)))| Ballot {
            id: entry(n),
            scores,
            because,
        })
        .collect();
    tally(&options, &ballots, true)
}

#[test]
fn the_largest_group_against_the_winner_keeps_its_most_named_fact() {
    let result = count(
        ["A", "B", "C"],
        &[
            ([10, 0, 0], &[]),
            ([10, 1, 0], &[]),
            ([10, 0, 1], &[]),
            ([2, 8, 0], &[entry(3)]),
            ([3, 0, 9], &[entry(5), entry(7)]),
            ([3, 0, 9], &[entry(7)]),
            ([9, 9, 0], &[]),
        ],
    );
    assert_eq!(
        result
            .points
            .iter()
            .map(|point| point.sum)
            .collect::<Vec<_>>(),
        [47, 18, 19]
    );
    assert_eq!(result.top, [option("A")]);
    assert_eq!(
        result.against,
        Some(Against {
            option: option("C"),
            ballots: vec![entry(5), entry(6)],
            fact: Some(entry(7))
        })
    );
}

#[test]
fn a_ballot_that_ties_the_winner_is_not_against_it() {
    let result = count(["A", "B"], &[([8, 8], &[]), ([2, 9], &[])]);
    assert_eq!(result.top, [option("B")]);
    assert_eq!(result.against, None);
}

#[test]
fn the_lower_option_letter_breaks_a_tie_between_groups_against_the_winner() {
    let result = count(
        ["A", "B", "C"],
        &[
            ([10, 0, 0], &[]),
            ([10, 0, 0], &[]),
            ([2, 8, 0], &[]),
            ([3, 0, 9], &[]),
        ],
    );
    assert_eq!(
        result.against,
        Some(Against {
            option: option("B"),
            ballots: vec![entry(3)],
            fact: None
        })
    );
}
