use hall_core::count::{Against, Ballot, Spread, Tally, median, tally};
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

fn numbers(values: &[u64], enough: bool) -> Tally {
    let ballots: Vec<_> = (1..).map(entry).zip(values.iter().copied()).collect();
    median(&ballots, enough)
}

#[test]
fn the_numbers_of_a_vote_have_a_middle_a_half_and_two_ends() {
    // Each expected value is from a count by hand of the sorted numbers.
    let cases: [(&[u64], _, _, _); 6] = [
        // 7
        (&[7], (7, 7), (7, 7), (7, 7)),
        // 5, 40
        (&[40, 5], (5, 40), (5, 40), (5, 40)),
        // 3, 5, 8, 14, 40
        (&[14, 3, 40, 8, 5], (8, 8), (5, 14), (3, 40)),
        // 3, 5, 8, 10, 14, 40
        (&[14, 3, 40, 10, 8, 5], (8, 10), (5, 14), (3, 40)),
        // 3, 5, 8, 10, 14, 15, 20, 40
        (&[20, 14, 3, 40, 10, 8, 5, 15], (10, 14), (8, 15), (3, 40)),
        // 0, 6, 6, 6, 1000000000000
        (
            &[6, 1_000_000_000_000, 6, 0, 6],
            (6, 6),
            (6, 6),
            (0, 1_000_000_000_000),
        ),
    ];
    for (values, middle, half, (lowest, highest)) in cases {
        let tally = numbers(values, true);
        let expected = Spread {
            lowest,
            half,
            middle,
            highest,
        };
        assert_eq!(tally.spread, Some(expected), "{values:?}");
        assert_eq!(tally.counted.len(), values.len());
        assert_eq!((tally.points.len(), tally.top.len()), (0, 0));
        assert_eq!(tally.against, None);
    }
}

#[test]
fn too_few_numbers_have_no_middle() {
    assert_eq!(numbers(&[], true).spread, None);
    let few = numbers(&[14], false);
    assert_eq!((few.spread, few.counted), (None, vec![entry(1)]));
}
