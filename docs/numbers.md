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
| CPU of other programs during the run: average, highest | 288%, 579% | 158%, 339% | 196%, 356% | average below 300% |
| Engine alone, decision: average for one act | 0.13 ms | 0.12 ms | 0.12 ms | 0.5 ms |
| The same: slowest act | 60 ms | 59 ms | 57 ms | 250 ms |
| Engine alone, forecast: average for one act | 0.12 ms | 0.12 ms | 0.12 ms | 0.5 ms |
| The same: slowest act | 59 ms | 60 ms | 61 ms | 250 ms |
| Slowest print of a card of the last vote: decision | 0.30 ms | 0.33 ms | 0.33 ms | 20 ms |
| The same: forecast | 0.31 ms | 0.33 ms | 0.34 ms | 20 ms |
| 500 connections write into one talk: slowest write | 54 ms | 59 ms | 74 ms | 250 ms |
| The same: slowest write in another talk | 49 ms | 51 ms | 63 ms | 300 ms |
| All 500 write the same fact: last card after the last write | 68 ms | 66 ms | 66 ms | 1 s |
| `hall run`, whole decision, width 50 | 10.5 s | 10.3 s | 10.6 s | **9.9 s, missed** |
| The same: time that the hall adds to each round | 118 ms | 113 ms | 121 ms | **100 ms, missed** |
| The same: time that the hall adds to each start | 2.6 ms | 2.4 ms | 2.6 ms | 100 ms |
| `hall run`, whole decision, width 16 | 26.6 s | 26.3 s | 26.1 s | 29.7 s |
| The same: time that the hall adds to each round | 69 ms | 66 ms | 63 ms | 100 ms |
| Memory of the process and the runner together | 40 MB | 41 MB | 41 MB | 500 MB |
| Most open files of the runner | 359 | 360 | 359 | 400 |
| Check of the saved talk with `hall verify` | 53 ms | 41 ms | 46 ms | 2 s |

Each decision had 1,521 or 1,522 starts and came to its answer. In a fourth talk of each run, the runner was killed one time and the process two times. No act was lost, doubled or refused.

**The missed goals:** at width 50 a decision takes 0.4 to 0.7 seconds more than the goal, and each round 13 to 21 ms more. The runner sends its calls in groups, but only one group at a time, and each group waits for the disk. In a run of 10.0 s with time stamps, the answers took 3.2 s, the cards 2.6 s and the count of the starts 1.1 s. One flush of the disk takes about 4.5 ms on this computer, and a group often needs two. The time of a run at width 50 forecasts the time at width 16 with a difference of 15% to 18%. The goal is 20%.

Run it again:

```
cargo test --release --locked -p hall --test load five_hundred_seats_ -- --ignored --nocapture --test-threads=1
```

## `hall why` after orders
Date: 2026-12-28. Engine only: no disk, no socket, no process and no model. Release build. The load average of the computer was 4.7 at the start. The measured code was older than the present code. Its change for the speed of `hall why` is the same.

The talks are a `decision` with two options and facts of about 125 characters. An order from the facts makes the agents start again from there, and `hall why` still shows the old texts. Each time is for one render of the text for a person, from 20 renders.

| Seats and facts for each seat | State of the talk | Saved rows | Text | Middle | Slowest |
|---|---|---|---|---|---|
| 50, 3 facts | 3 orders, ended | 1,758 | 138,532 bytes | 1.4 ms | 1.6 ms |
| 500, 1 fact | 12 orders, ended | 39,500 | 2,520,060 bytes | 25 ms | 26 ms |
| 500, 3 facts | no order, one vote open | 4,040 | 225,679 bytes | 2.2 ms | 2.3 ms |
| 500, 3 facts | 3 orders, ended | 16,158 | 1,410,650 bytes | 13 ms | 15 ms |
| 500, 3 facts | 9 orders, ended | 40,386 | 3,611,952 bytes | 34 ms | 35 ms |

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

Both runs used older code. They are not a measure of the present program.

## One real decision
Date: 2026-12-26. The owner asked a real question. The question and the result are private.

- 7 seats: 6 of Claude Code (Opus, Sonnet and Haiku, 2 each) and 1 of Codex.
- 49 of at most 84 starts, about 90 seconds. All six rounds ended.
- 9 tries were refused, 7 of them from Haiku. One seat of Haiku gave no answer in one step.
- The Codex agent held the lock of its seat in each of its 6 starts, and the lock was free after each one. A script looked at the lock about once each second.

## One real review
Date: 2026-12-28. The agents reviewed the README and the guide of this program.

- 5 seats of Claude Code (Opus): 4 reviewers and 1 author.
- 11 of at most 18 starts. All 4 reviewers voted, and the talk ended with an answer.
- All 4 reviewers wrote the same finding, so the result showed it 4 times. After this run, `review` got the way to name such texts as one.
