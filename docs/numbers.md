# Measured numbers

These numbers are a report, not a promise. The tests do not fail because of a slow time. They fail if an act is lost, doubled or refused.

## Load on one computer
- Date: 2026-12-28
- Computer: Apple M1 Max, 10 cores, 64 GB, macOS 27.2.1
- Build: release, Rust version of `rust-toolchain.toml`
- Other programs used the computer at the same time. 100% CPU is one of 10 cores.
- All texts are invented.

Each time starts at one common signal and ends at the complete answer. A saved act is on the disk before its answer.

| Measurement | Run 1 | Run 2 | Run 3 | Goal |
|---|---|---|---|---|
| CPU of other programs during the run: average, highest | 178%, 308% | 169%, 325% | 226%, 461% | average below 300% |
| 1,000 open connections write one act each: answers below 100 ms | 1,000 | 1,000 | 1,000 | 990 |
| The same: middle, 99 of 100, slowest | 64, 67, 67 ms | 60, 63, 63 ms | 88, 91, 91 ms | |
| 1,000 cards with `next`: slowest | 15 ms | 14 ms | 13 ms | |
| 1,000 writes and 1,000 cards together: slowest write | 81 ms | 91 ms | 77 ms | |
| 1,000 `hall say` programs: last exit after the signal | 0.23 s | 0.20 s | 0.21 s | 10 s |
| 1,000 waits, 50 writers close the step: slowest write | 32 ms | 31 ms | 20 ms | 100 ms |
| The same: last card after the last write | 56 ms | 61 ms | 62 ms | 1 s |
| 25 talks with 1,000 waits stop together: last wait answer | 66 ms | 54 ms | 52 ms | 1 s |
| The same: slowest write in another talk | 57 ms | 40 ms | 39 ms | 100 ms |
| Engine alone, 50 seats: average for one act | 0.008 ms | 0.008 ms | 0.008 ms | 0.05 ms |

All three runs met each goal, and no act was lost, doubled or refused. The row with writes and cards together has no goal.

In an earlier try on the same day, one of the 1,000 `hall say` programs ended with an error, and the other programs used 302% CPU on average. Probably the queue of the process had no place for it: a Mac keeps 128 clients there. A client now tries again for up to 2 seconds. The three runs above have this change.

In the test with the programs, all 1,000 are started before the signal. The signal gives each one its text.

Run it again:

```
cargo test --release --locked -p hall --test load one_thousand_clients_report_load_times -- --ignored --exact --nocapture
```

## One talk with 500 seats
On the same computer and day, with the release build. A small program stands in for each agent. It works 0.2 seconds and writes as many texts as the step permits.

| Measurement | Run 1 | Run 2 | Run 3 | Goal |
|---|---|---|---|---|
| CPU of other programs during the run: average, highest | 212%, 509% | 203%, 511% | 191%, 601% | average below 300% |
| Engine alone, decision: average for one act | 0.13 ms | 0.13 ms | 0.13 ms | 0.5 ms |
| The same: slowest act | 66 ms | 68 ms | 66 ms | 250 ms |
| Engine alone, forecast: average for one act | 0.13 ms | 0.13 ms | 0.12 ms | 0.5 ms |
| The same: slowest act | 67 ms | 69 ms | 64 ms | 250 ms |
| Slowest print of a card of the last vote: decision | 0.32 ms | 0.36 ms | 0.34 ms | 20 ms |
| The same: forecast | 0.48 ms | 0.27 ms | 0.27 ms | 20 ms |
| 500 connections write into one talk: slowest write | 57 ms | 63 ms | 60 ms | 250 ms |
| The same: slowest write in another talk | 54 ms | 59 ms | 38 ms | 300 ms |
| All 500 write the same fact: last card after the last write | 70 ms | 68 ms | 75 ms | 1 s |
| `hall run`, whole decision, width 50 | 28.1 s | 28.6 s | 29.3 s | **9.9 s, missed** |
| The same: time that the hall adds to each round | 652 ms | 667 ms | 686 ms | **100 ms, missed** |
| The same: time that the hall adds to each start | 14 ms | 14 ms | 15 ms | 100 ms |
| `hall run`, whole decision, width 16 | 30.1 s | 30.9 s | 34.2 s | **29.7 s, missed** |
| The same: time that the hall adds to each round | 104 ms | 112 ms | 146 ms | **100 ms, missed** |
| Memory of the process and the runner together | 28 MB | 28 MB | 28 MB | 500 MB |
| Most open files of the runner | 187 | 201 | 178 | 400 |
| Check of the saved talk with `hall verify` | 46 ms | 46 ms | 44 ms | 2 s |

Each decision had 1,520 to 1,522 starts and came to its answer. In a fourth talk of each run, the runner was killed one time and the process two times. No act was lost, doubled or refused.

**The missed goals:** a width of 50 is hardly faster than 16 here. At most 19 of 50 places had an agent at the same time. The cause is not measured yet. The time of a run at width 50 can not be used to forecast the time at width 16: the difference was 61% to 64%, and the goal was 20%.

Run it again:

```
cargo test --release --locked -p hall --test load five_hundred_seats_ -- --ignored --nocapture --test-threads=1
```

## Kills and repeats
On the same computer on 2026-12-25, with the debug build:

- 100 kills of the process under load: 3,290 saved acts, none lost and none doubled. 50 kills came after the commit and before the answer.
- 50 rounds with 200 ballots and four orders at the same time: 1,483 ballots saved, 8,517 refused. No old ballot counted.

A kill is not a loss of power. No test fills a real disk.

## A small model alone
Date: 2026-12-25. Model: Claude Haiku 5.5. Each agent gets one line, "Run `hall next WORD` and do what it says.", and no other help. The plan is 4 talks with 5 seats, one talk after the other.

A part is one agent, from its first card to the end of the talk. It is whole if the agent gave a valid entry in each step that asked for one. A pass in a vote does not count.

| | Run 1 | Run 2 |
|---|---|---|
| Code | `cb1b8ef` | `70cfe2e` |
| Starts | 5 of 20 | 20 of 20 |
| Whole parts, goal 18 of 20 | 0 of 5, not finished | **5 of 20, goal missed** |
| Reported tokens | 207,000 (4 of 5 starts) | 1,722,218 |
| Reported cost | $0.0088 (4 of 5 starts) | $0.0603 |

**Run 1** was stopped in the first talk. One agent ended after its first step, and the others waited for it. The talk had no result, so no part is whole. The summary of the test printed "4 of 5", because it did not look at the result then.

After run 1, two texts changed: the answer to a saved entry, and the end of a wait. Both now say that the seat is not finished. The test also no longer waits for an agent that ended. So run 2 is no independent proof of the old texts, and the two runs can not be compared directly.

**Run 2:** 19 of 20 agents came to the end of their talk. 14 of them passed in the first vote, and this is the reason for the missed goal. Why they passed is not proved. One agent stopped in step 2: it wrote a second command after its answer, and its permission rule refused the call. Three talks ended with too few votes, and one had an answer.

The number of whole parts is an open point for the next milestone.

## One real decision
Date: 2026-12-26. The owner asked a real question. The question and the result are private.

- 7 seats: 6 of Claude Code (Opus, Sonnet and Haiku, 2 each) and 1 of Codex.
- 49 of at most 84 starts, about 90 seconds. All six rounds ended.
- 9 tries were refused, 7 of them from Haiku. One seat of Haiku gave no answer in one step.
- The Codex agent held the lock of its seat in each of its 6 starts, and the lock was free after each one. A script looked at the lock about once each second.
