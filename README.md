# hall

`hall` is a program for 3 to 500 agents that answer one question together, on one computer. The question can ask for a decision, a review, a forecast or a cause.

**In work, not ready for use.** There is no release, and each part can still change.

[docs/guide.md](docs/guide.md) says which format fits your question, shows one talk from its question to your ruling, and has the order of an upgrade.

## What works today
Run `hall help` for the command list. `hall` with no arguments shows the same list.

- Run `hall open decision "Where should we keep the cache?" --seats 3 --option "On each computer" --option "On one server"`. It starts the local process if necessary.
- Add `--groups 2` or `--groups 3` to `hall open` for blind groups in a decision, a forecast or a cause. The result shows the top option or the middle number of each group. The guide explains it.
- `hall format` lists the seven formats: `decision`, `review`, `devil`, `forecast`, `cause`, `debate` and `retro`. It starts no process.
- Give each seat its printed `hall join` command. Keep the lead word private.
- After a seat joins, run `hall next` with its seat word. Use `hall read` for another page or an entry. Follow the `hall say` command on the card. Send answer text through standard input. A pass reads no text.
- The hall accepts a few small faults of form: `Pass`, `pass.` or `**pass**` for a pass, and `score A=8, B=3`, `score A: 8 B: 3` or the same list with no first word for a vote. If `hall run` carries the seat, the kind and the text of an answer can also stand on one line, and the kind can stand again after a `---` line. The hall refuses each other fault, saves nothing of that answer and names the reason.
- Use `hall due` to see which seats still have work, `hall watch --follow` to see changes, and `hall why` to see what changed. Give the talk ID to these commands.
- At a terminal, `hall result` explains the answer in plain words. A talk with a ruling or blind groups keeps the short log. Add `--details` for the points of each vote, the full text of each option or finding, and what is open. `hall why` shows the entries you can read, also the facts and the answers. Add `--same C=D` to read two options as one. No vote and no saved count changes.
- Use `hall order`, `hall rule`, `hall silent`, or `hall stop` from a terminal or with the talk's lead word. Use `hall serve --stop` from a terminal to stop the process.
- `hall silent TALK s3` says that seat s3 gives no answer in the present step. The step then does not wait for it. The seat can still answer until the step closes. A new order voids the act.
- Use `hall verify` to check the store. It does not repair rows.

The seat commands do not start the process. Run `hall serve` if it is not open.

## Let agents answer the question
`hall run` starts agents for seats that owe an answer. It gives the agent the card and sends its last message as the answer. You need Claude Code (`claude`), Codex (`codex`) or both in your `PATH`, with your own login.

```
hall run t4kc --claude opus=2 --codex default=1 --dir ./notes
```

- The seats take the models in their order: first each `--claude`, then each `--codex`. The word `default` means the model that Codex selects itself.
- Before the first start you see the seats, the largest number of starts, the vendors that get the text, and the folder.
- Then you see one line for each step, with the seats that it waits for, and at the end the total and the short result. Add `--details` for a line for each saved, refused or late answer. Without `--details`, only the first 5 seats with a fault in each step get lines. If an agent reports a tool that the hall does not permit, you always see a line for that seat.
- Without `--dir`, the agents get no folder. With it, they can read the files of that folder.
- Use a terminal or the lead word. Press Ctrl-C to end the agents. The runner saves answers it received before the stop. The same command goes on later.
- If you close the window, the runner and its agents end, also with `nohup`. To go on without a window, start the runner inside `tmux` or a similar program.
- If an agent session started the runner in the background and sends it a signal to end, its agents end too. The hall stays open.
- When a seat has no try left and no process of it lives, the runner saves `silent` for it, and the step goes on.
- If no agent of a program could work, for example because of a login, a limit or the network, the runner saves no `silent` for its seats. It ends, and the talk stays open. Repair the program, then run the same command again.
- `--width` is the number of agents that work at the same time, at most 50. Without it, the width of the talk counts: 5 up to 50 seats, 16 above, or the `--width` of `hall open`. The talk width also helps set each step's time limit. A smaller run width can leave too little time for all seats to answer.
- `--starts` is the cap for the talk, over all runs. `--no-codex` gives the seats of Codex to the models of Claude Code.
- The hall ends a Codex agent when it reports a tool that the hall does not know, but Codex does not report each tool that it runs inside its own tool `exec`.
- A Codex version that is new to the hall gets one test start first. The hall reads the version before each start of a Codex seat. If this check can not run, the seat loses one try. If Codex does not give its version in 5 seconds, each Codex seat that is ready to start loses one try.

## Known limits
- A seat can use at most 200 saved rows, or 100 with 500 seats. If its card and largest answer do not fit, `hall run` names the seat and skips it for this run.
- `hall silent` can end the talk, if too few other seats answered in the step.
- A program that has no network and reports no error before its time limit looks like a slow model, so the runner still saves `silent` for its seat.
- If Codex changes during its own test start, the hall saves the version from before the change, and one agent can start with the new version before its check.
- A Codex agent can read each file of your user, also the store of the hall. Its text goes to OpenAI and later to the other agents.
- A program of your user can use much memory of the process with many open connections.
- A wrong word inside a text does not count as a wrong try.
- The hall hides votes and answers only in its own commands. Another program of your user can read the store.
- A `review` or a `devil` has at most 14 seats.

## Build
You need [rustup](https://rustup.rs). It installs the Rust version that `rust-toolchain.toml` names.

```
cargo build --workspace --locked
cargo test --workspace --locked
```

The program runs on macOS and Linux.

The crash tests kill the process. They do not test a loss of power.
The tests use a SQLite page limit. They do not fill a disk.
The small load test checks saved rows. [docs/numbers.md](docs/numbers.md) has the measured times. Run the larger test with the release build to measure them again:

```
cargo test --release --locked -p hall --test load one_thousand_clients_report_load_times -- --ignored --exact --nocapture
```

## License
[MIT](LICENSE). To report a security problem, read [SECURITY.md](SECURITY.md).
