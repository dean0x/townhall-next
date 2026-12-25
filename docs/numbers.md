# Measured numbers

These numbers are a report, not a promise. The tests do not fail because of a slow time. They fail if an act is lost, doubled or refused.

## Load on one computer
- Date: 2026-12-25
- Computer: Apple M1 Max, 10 cores, 64 GB, macOS 27.2.1
- Build: release, Rust version of `rust-toolchain.toml`
- Other programs used the computer at the same time.
- All texts are invented.

Each time starts at one common signal and ends at the complete answer. A saved act is on the disk before its answer.

| Measurement | Run 1 | Run 2 | Run 3 | Goal |
|---|---|---|---|---|
| 1,000 open connections write one act each: answers below 100 ms | 433 | 1,000 | 1,000 | 990 |
| The same: middle, 99 of 100, slowest | 101, 105, 105 ms | 68, 72, 72 ms | 65, 68, 68 ms | |
| 1,000 cards with `next`: slowest | 11 ms | 13 ms | 11 ms | |
| 1,000 writes and 1,000 cards together: slowest write | 105 ms | 95 ms | 75 ms | |
| 1,000 `hall say` programs: last exit after the signal | 0.67 s | 0.91 s | 0.53 s | 10 s |
| 1,000 waits, 50 writers close the step: slowest write | 26 ms | 18 ms | 24 ms | 100 ms |
| The same: last card after the last write | 61 ms | 63 ms | 63 ms | 1 s |
| 25 talks with 1,000 waits stop together: last wait answer | 64 ms | 55 ms | 54 ms | 1 s |
| The same: slowest write in another talk | 48 ms | 40 ms | 41 ms | 100 ms |
| Engine alone, 50 seats: average for one act | 0.008 ms | 0.007 ms | 0.007 ms | 0.05 ms |

Run 1 missed the first goal. The cause is not proved: the computer was busy in all three runs. The code before the last corrections ran in turns with runs 2 and 3, and it also met the goal.

In the test with the programs, all 1,000 are started before the signal. The signal gives each one its text.

Run it again:

```
cargo test --release --locked -p hall --test load one_thousand_clients_report_load_times -- --ignored --exact --nocapture
```

## Kills and repeats
On the same computer and date, with the debug build:

- 100 kills of the process under load: 3,290 saved acts, none lost and none doubled. 50 kills came after the commit and before the answer.
- 50 rounds with 200 ballots and four orders at the same time: 1,483 ballots saved, 8,517 refused. No old ballot counted.

A kill is not a loss of power. No test fills a real disk.
