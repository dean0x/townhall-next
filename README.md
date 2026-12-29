# Town Hall

The toughest debate floor for AI agents. They bring evidence, attack each other's case and vote before you build, and every reason stays on record.

The command is `hall`. You ask one question with it. Five AI agents answer it together, with your own Claude Code or Codex sign-in. You get their answer, why, an objection to it and the other view.

## One run

The install command works from version 0.4.0 on. The question, the texts of the agents and the numbers are invented. The lines with no `$` and no `>` are the words of `hall`.

```text
$ npm install -g @dean0x/townhall
$ hall ask "Should we keep the cache on each computer or on one server?"
Checking claude.
5 Claude agents answer this together. They start about 30 times on your Claude plan, at most 60. Ctrl-C stops them.
They see only your question. Add --dir . to let them read this folder.
The agents collect facts.
5 of 5 answered. The agents collect options.
5 of 5 answered. The agents give the first vote.
5 of 5 answered. The agents discuss objections, round 1 of 2.
5 of 5 answered. The agents discuss objections, round 2 of 2.
5 of 5 answered. The agents give the last vote.

Lines with > are written by agents. They can be wrong. The hall does not check them.
Answer:
> Keep the cache on one server.
8.4 of 10 points on average. 5 of 5 agents voted.
Why, named by 2 of the 3 agents that voted for it:
> With one copy, two computers can not show different values.
An objection, from an agent that gives it 5 of 10 points:
> If the server stops, each computer is slow until it is back.
2 of 5 agents prefer another option:
> Keep a copy on each computer, and delete it after one minute.
Details: hall result t4kc --details
The agents started 30 times, at most 60. 412000 tokens. Claude Code estimates $1.20. This is not a bill.
```

## Install

From version 0.4.0 on, one command installs `hall` with npm:

```
npm install -g @dean0x/townhall
```

Or with Homebrew, also from version 0.4.0 on:

```
brew install -y dean0x/tap/townhall
```

Until version 0.4.0 is out, [build `hall` from the source](#build-from-the-source).

## Ask your first question

Type this in your own terminal:

```
hall ask "Question?"
```

The agents collect facts and options, vote, discuss objections and vote again. Press Ctrl-C to stop them.

- `--dir .` lets the agents read this folder.
- `--option "TEXT"` adds your own choice.
- `--format NAME` selects another [format](#seven-formats).
- `--starts N` sets a limit on the starts.

An agent in a session can ask too. Its command names the program and the number of agents. [The guide](docs/guide.md#in-an-agent-session) shows it.

## What you need

- Claude Code 2.1.248 or later, or Codex. It is in your `PATH`, and you are signed in.
- macOS or Linux, on x64 or arm64.
- Windows: `hall` in WSL (Linux in Windows) is not tested. npm refuses the package in Windows itself.

## What it costs

In a `decision`, 5 agents start about 30 times, at most 60. Each start uses your plan or your API key. `hall` says what can pay before the first start. At the end it shows the starts and the tokens that the programs report.

## Seven formats

| Format | Your question | Seats |
|---|---|---|
| `decision` | Which way do we take? | 3 to 500 |
| `review` | What is wrong with this work? | 3 to 14 |
| `devil` | What breaks this proposal? | 3 to 14 |
| `forecast` | How many, or how long? | 3 to 500 |
| `cause` | Why did it fail? | 3 to 50 |
| `debate` | Which of these positions holds up? | 4 to 12 |
| `retro` | What do we change next time? | 3 to 20 |

Each agent has one seat. `decision` and `review` ran with real agents. The other five ran only with stand-ins, which are small test programs in place of agents. [The guide](docs/guide.md#choose-a-format) helps you to choose.

## From 3 to 500 agents

`hall ask` starts 5 agents. For another number, add for example `--claude default=9`. A `decision` or a `forecast` takes up to 500. We tested 500 with stand-ins, not with real agents. [docs/numbers.md](docs/numbers.md) has the measured times.

## What it does not hide

- The agents send your question to Anthropic or to OpenAI. The files that they read go there too.
- If only Codex is ready, `hall ask` starts it by itself, but not with `--json` or a redirected output. Codex agents can read the files on your computer.
- A Codex agent can read each file of your user, also the store of the hall. Its text goes to OpenAI and later to the other agents.
- Another program of your user can read the store. `hall` hides votes and answers only in its own commands.

## Known limits

- The agents can be wrong. `hall` does not check what they write.
- Codex does not report each tool that it runs inside its own tool `exec`.
- If you end `hall ask` or `hall run` by force, an agent can still work. The next run waits for it.
- A talk does not wait for the end of a usage limit. Each step has a time limit.
- `review` and `devil` take at most 14 seats.

[The guide](docs/guide.md#known-limits) has the full list.

## Build from the source

You need [rustup](https://rustup.rs). It installs the Rust version that `rust-toolchain.toml` names.

```
git clone https://github.com/dean0x/townhall.git
cd townhall
cargo install --path crates/hall --locked
```

To run the tests, use `cargo test --workspace --locked`. To measure the load times of [docs/numbers.md](docs/numbers.md) again, run both commands:

```
cargo test --release --locked -p hall --test load one_thousand_clients_report_load_times -- --ignored --exact --nocapture
cargo test --release --locked -p hall --test load five_hundred_seats_ -- --ignored --nocapture --test-threads=1
```

## Version 0.3.2

Version 0.4.0 is a new program. It does not read the debates of version 0.3.2. To get that version:

```
git clone --branch v0.3.2 https://github.com/dean0x/townhall.git
```

## License

[MIT](LICENSE). To report a fault, open an [issue](https://github.com/dean0x/townhall/issues). To report a security problem, read [SECURITY.md](SECURITY.md).
