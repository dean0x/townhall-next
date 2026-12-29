use hall_core::count::{Against, Ballot, Spread, Tally, agreed, median, tally};
use hall_core::entry::EntryNo;
use hall_core::text::{Join, OptionId};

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

/// The groups that the ballots name as the same, with the ballots of the weakest pair of each. A
/// ballot is its groups with a comma between them, or nothing.
fn groups(ballots: &[&str]) -> Vec<(String, usize)> {
    let parse = |text: &str| Join::parse(text).unwrap_or_else(|| panic!("No join: {text}"));
    let ballots: Vec<Vec<Join>> = ballots
        .iter()
        .map(|ballot| {
            ballot
                .split(',')
                .filter(|g| !g.is_empty())
                .map(parse)
                .collect()
        })
        .collect();
    let ballots: Vec<_> = ballots.iter().map(Vec::as_slice).collect();
    agreed(&ballots)
        .into_iter()
        .map(|group| (group.join.to_string(), group.ballots))
        .collect()
}

fn expect(ballots: &[&str], wanted: &[(&str, usize)]) {
    let wanted: Vec<_> = wanted.iter().map(|&(g, n)| (g.to_owned(), n)).collect();
    assert_eq!(groups(ballots), wanted, "{ballots:?}");
}

#[test]
fn a_pair_is_the_same_only_with_more_than_half_of_the_ballots_and_at_least_two() {
    expect(&["A=B", "A=B", "", ""], &[]);
    expect(&["A=B", "A=B", "A=B", ""], &[("A=B", 3)]);
    expect(&["A=B"], &[]);
    expect(&["A=B", "A=B"], &[("A=B", 2)]);
    expect(&["A=B", "A=B", "", "", ""], &[]);
    expect(&["A=B", "A=B", "A=B", "", ""], &[("A=B", 3)]);
    expect(&[], &[]);
}

#[test]
fn a_group_needs_each_of_its_pairs_so_no_chain_joins() {
    // A=B: 3 of 5. B=C: 3 of 5. A=C: 1 of 5.
    let ballots = ["A=B", "A=B", "B=C", "B=C", "A=B=C"];
    expect(&ballots, &[("A=B", 3)]);
    let mut turned = ballots;
    for _ in 0..ballots.len() {
        turned.rotate_left(1);
        expect(&turned, &[("A=B", 3)]);
        let mut back = turned;
        back.reverse();
        expect(&back, &[("A=B", 3)]);
    }
}

#[test]
fn the_pairs_with_the_most_ballots_come_first() {
    // B=C: 4 of 5. A=B: 3 of 5. A=C: 2 of 5.
    let ballots = ["B=C", "B=C", "A=B", "A=B=C", "A=B=C"];
    expect(&ballots, &[("B=C", 4)]);
}

#[test]
fn a_group_of_more_letters_has_the_number_of_its_weakest_pair() {
    // Each pair with D: 3 of 4. Each other pair: 4 of 4.
    let ballots = ["A=B=C=D", "A=B=C=D", "A=B=C=D", "A=B=C"];
    expect(&ballots, &[("A=B=C=D", 3)]);
    // Two groups of one vote stay two groups.
    expect(&["A=B,C=D", "A=B,C=D"], &[("A=B", 2), ("C=D", 2)]);
}
