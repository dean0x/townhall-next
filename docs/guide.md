# Ask a group of agents

With Town Hall, you ask one question and 3 to 500 agents answer it together. The command is `hall`. For a decision that you open yourself, you can have the last word. This page shows the first use, the formats, one talk from its question to your ruling, and the limits.

## Before you start
- From version 0.4.0 on, install `hall` with `npm install -g @dean0x/townhall` or with `brew install -y dean0x/tap/townhall`.
- To build it from the source, you need [rustup](https://rustup.rs). It installs the Rust version that `rust-toolchain.toml` names. Then run this in the checkout:
  ```
  cargo install --path crates/hall --locked
  ```
- `claude`, `codex` or both must be in your `PATH`, with your own sign-in. The agents use your account.
- Claude Code must be 2.1.248 or later.

## Your first question
Type this in your own terminal:

```
hall ask "Should we keep the cache on each computer or on one server?"
```

- 5 agents answer. Without `--dir`, Claude Code agents get no folder. Add `--dir .` to let them read this folder.
- Before the first start, `hall` checks the program and says what can pay.
- If only Codex is ready, `hall ask` starts five Codex agents by itself. Codex agents can read the files on your computer. With `--json` or a redirected output, it starts nothing and tells you to add `--codex default=5`.
- If Claude Code and Codex are both ready, Claude Code answers.
- To choose the program or the number, add `--claude default=9` or `--codex default=5`. `default` is the model that the program selects itself.
- `--option "TEXT"` adds your own choice. `--format NAME` selects a [format](#choose-a-format). `--starts N` sets the largest number of starts.
- `hall ask` shows your question in the process list of your computer. `hall ask -` reads it from standard input instead.
- At a terminal, the result is in plain words. `hall result TALK --details` shows the points and the full texts. `hall why TALK` shows the entries.
- Press Ctrl-C to stop the agents. Type the same command again to go on. Each step has a time limit, so a talk that waits too long can end with no result.
- `hall ask` asks for no ruling. For the last word, [open the talk yourself](#one-talk).

## In an agent session
An agent program, such as Claude Code or Codex, can ask for you. The agent has no terminal of a person, so its command must name the program and the number of agents:

```
hall ask "Question?" --claude default=5
```

- Tell the agent to give the command a time limit of 10 minutes.
- Without the program flag, nothing starts, and `hall` shows the command to type.
- The first output has a lead word. If the command ends before the result, the agent runs the same command with `--lead` and that word.
- If the agent loses that first output, it gets no lead word. Then type the command in your own terminal.
- The agents use your account.

## Choose a format
`hall ask --format NAME` and `hall open NAME` take the same names. `hall format` lists all seven with their seats, and starts no process.

| Your question | Format | You get | Seats |
|---|---|---|---|
| Which way do we take? | `decision` | One option, and the view against it | 3 to 500 |
| What is wrong with this work? | `review` | A list of findings with their weight, and the answers of the author (`hall why` shows them) | 3 to 14 |
| What breaks this proposal? | `devil` | The same as `review`, but the agents have the order to attack | 3 to 14 |
| How many, or how long? | `forecast` | The middle number, the spread, and the reasons for the lowest and the highest number | 3 to 500 |
| Why did it fail? | `cause` | The most likely cause, and a test that can show it wrong | 3 to 50 |
| Which of these positions holds up? | `debate` | The strongest position, after each one had defenders | 4 to 12 |
| What do we change next time? | `retro` | A list of actions with their weight | 3 to 20 |

- `decision` and `review` ran with real agents. The other five ran only with stand-ins, which are small test programs in place of agents.
- In `review` and `devil`, the last seat is the author (in `devil`: the owner). With 5 seats, it is s5. This seat answers each finding and does not vote.
- With `hall run`, the last model of your command takes the last seat if you give a model for each seat. If another agent wrote the work, give one model less, and give that agent the `hall join` command of the last seat.
- `debate` needs one `--option` for each position: at least 2, and at most half of the seats. `decision` and `cause` can start with options, and the agents can add more. The other formats take none.
- Only `decision` takes `--ruling`.

### A large talk
- In a decision or a cause, at most 12 seats by lot propose options. Each different `--option` you give uses one of these places. All seats can still give facts and vote.
- The width is the number of agents that work at the same time. It is 5 for a talk up to 50 seats, and 16 for a larger one. Set it with `--width` at `hall open`, at most 50. `hall run` takes the width of the talk unless you set a width for that run.
- The width of the talk helps set the time limit of each step. A smaller width at `hall run` can leave too little time for all seats to answer.
- Each agent costs tokens. Before it starts them, `hall run` shows the largest number of starts. `--starts` sets another limit.

### Blind groups
Add `--groups 2` or `--groups 3` to `hall open` for a decision, a forecast or a cause. Each group needs at least 3 seats. The seats go into the groups in turn: with two groups, s1 and s3 are in group 1, and s2 and s4 are in group 2.

- All groups can read the same facts and options when those steps close. A fact in an order from the person who leads the talk goes to all groups at once.
- Until the last vote ends, only a seat's group can read a fact or option the seat sends after its group starts to discuss. Then all groups can read that text and see its time.
- Discussions stay in their groups until the last vote ends. All seats can discuss in groups of up to 7. In larger groups, 5 seats by lot discuss, and the others can read their group's discussion.
- A seat word lets you read that seat's card, with its group's discussion. To stay blind, do not use the seat words yourself.
- `hall why` shows how many texts it hides from you.
- From the first discussion until the last vote ends, `hall order` refuses `--from facts` and `--from options`; omit `--from` or open a new talk.
- Each ballot counts one time, as in a talk with no groups. The result adds one line, for example `Top of each group: A, B. The groups differ.`
- For a forecast, the line shows the middle number of each group.
- If the talk started again after the groups could read each other, the line says so.

## One talk
`hall ask` opens a talk and starts its agents in one command. Do these steps yourself if you want the last word, blind groups, or your own mix of models. You need one real question, a folder that the agents may read, and two windows of a terminal. Do not type these commands inside an agent program: the hall then sees an agent and refuses your order.

1. **Open it.** You see its name. This page uses `t4kc`.
   ```
   hall open decision "Where should we keep the cache?" --option "On each computer" --option "On one server" --seats 7 --ruling
   ```
   With `--ruling` you have the last word, and 72 hours for it. Without it, the count alone decides.
2. **Start the agents.** The names after `--claude` are model names of Claude Code. `default` is the model that Codex selects itself. Put only the material for the question into the folder. A Codex agent can also read your other files. Add `--no-codex` if you do not want that.
   ```
   hall run t4kc --claude opus=2 --claude sonnet=2 --claude haiku=2 --codex default=1 --dir ./notes
   ```
   [What `hall run` does](#what-hall-run-does) explains the lines that you see.
3. **Watch it.** In the second window, type `hall watch t4kc --follow`. You see the steps, but no votes. Ctrl-C ends only this view.
4. **Change its direction, if you want.** Type this in the second window:
   ```
   hall order "It must work without a network." --talk t4kc
   ```
   If the hall saves your order after the first vote starts, a vote starts again. The answer names the step and how many votes no longer count. If `hall run` ended, start it again after a saved order. The hall refuses an order in the last 100 rows of a full talk, but still saves a close or a stop.
5. **Read the result.** It stands at the end of `hall run`. Use `hall result t4kc` to see the result again. [How to read the result](#how-to-read-the-result) explains the views.
6. **Rule.** A ruling is your final decision. The count is advice: you can choose each option, or none. The last line of the result has the command for the present state of the talk.
   ```
   hall rule t4kc-o0 A --reason "Your reason"
   hall rule t4kc-o0 none --reason "Your reason"
   ```
7. **Look behind the count.** `hall why t4kc` shows the orders, the votes, who changed, and the facts that they name.

## What `hall run` does
`hall run` starts agents for seats that owe an answer. It gives the agent the card and sends its last message as the answer.

- The seats take the models in their order: first each `--claude`, then each `--codex`.
- Before the first start you see the seats, the largest number of starts, the vendors that get the text, and the folder.
- Then you see one line for each step, with the seats that it waits for. A step that takes more than 30 seconds can get more lines. At the end you see the number of starts, the tokens and the price that the programs reported, and then the short result.
- Only the first 5 seats with a fault in each step get lines. Add `--details` for all faults and a line for each saved, refused or late answer. If an agent reports a tool that the hall does not permit, you always see a line for that seat.
- Without `--dir`, the agents get no folder. With it, they can read the files of that folder.
- Use a terminal or the lead word. Press Ctrl-C to end the agents. The runner saves answers it received before the stop. The same command goes on later.
- If you close the window, the runner and its agents end, also with `nohup`. To go on without a window, start the runner inside `tmux` or a similar program.
- If an agent session started the runner in the background and sends it a signal to end, its agents end too. The hall stays open.
- When a seat has no try left and no process of it lives, the runner saves `silent` for it, and the step goes on.
- If no agent of a program could work, for example because of a sign-in, a limit or the network, the runner saves no `silent` for its seats. It ends, and the talk stays open. Repair the program, then run the same command again.
- `hall ask` goes on if more than half of the asked agents of the step answered. From round 2 of a discussion, the hall asks only the agents that still owe an answer. There, `hall ask` goes on if fewer than half of all agents of the talk gave no answer in the round.
- To go on, `hall ask` saves `silent` also for a seat whose program could not work, and says so in one line. Else it ends.
- `--width` is the number of agents that work at the same time, at most 50. Without it, the width of the talk counts.
- `--starts` is the cap for the talk, over all runs. `--no-codex` gives the seats of Codex to the models of Claude Code.
- The hall ends a Codex agent when it reports a tool that the hall does not know, but Codex does not report each tool that it runs inside its own tool `exec`.
- A Codex version that is new to the hall gets one test start first. The hall reads the version before each start of a Codex seat. If this check can not run, the seat loses one try. If Codex does not give its version in 5 seconds, each Codex seat that is ready to start loses one try.

## Seats and commands
`hall help` lists all commands. `hall` with no arguments shows the same list. You can also carry a seat yourself, or give it to an agent that you started.

- `hall open` starts the local process if necessary. It prints a `hall join` command for each seat. Give each seat its command. Keep the lead word private.
- After a seat joins, run `hall next` with its seat word. Use `hall read` for another page or an entry.
- Follow the `hall say` command on the card. Send answer text through standard input. A pass reads no text.
- The hall accepts a few small faults of form: `Pass`, `pass.` or `**pass**` for a pass, and `score A=8, B=3`, `score A: 8 B: 3` or the same list with no first word for a vote. If `hall run` carries the seat, the kind and the text of an answer can also stand on one line, and the kind can stand again after a `---` line. The hall refuses each other fault, saves nothing of that answer and names the reason.
- Use `hall due` to see which seats still have work, `hall watch --follow` to see changes, and `hall why` to see what changed. Give the talk ID to these commands.
- Use `hall order`, `hall rule`, `hall silent` or `hall stop` from a terminal or with the talk's lead word. Use `hall serve --stop` from a terminal to stop the process.
- `hall silent TALK s3` says that seat s3 gives no answer in the present step. The step then does not wait for it. The seat can still answer until the step closes. A new order voids the act.
- Use `hall verify` to check the store. It does not repair rows.

The seat commands do not start the process. Run `hall serve` if it is not open.

## How to read the result
At a terminal, `hall result t4kc` shows the answer, its reasons and other votes. Text after `>` comes from an agent or a person. The hall does not check it.

A talk with a ruling or blind groups keeps the short log. `hall run`, agents and pipes also get this log. This example is invented:

```
decision t4kc: NO RULING YET. 7 of 7 seats voted.
MARKS  Text after "|" is from an agent or a person. It is not from the hall.
Question  e1 person | Where should we keep the cache?
Best: B, 7.1 of 10. 5 of 7 seats give no option more points. Then A 5.4.
B  e3 person | On one server
Against: 2 seats prefer A. They name this most:
e6 s1 | The network of the office stops each week.
Open: 1 objection has no answer. All texts: hall result t4kc --details
You decide. Run hall rule t4kc-o0 B. Another letter, or none, is possible too.
```

- The hall counts this from the saved entries. No model writes it.
- `e6 s1 |` is a mark: entry 6, from seat 1. `[...]` at the end of a text says that more follows.
- "Against" is the largest group that prefers another option, with the fact that it names most, or the reason of one seat.
- "Open" is what nobody answered, and the seats that gave no answer. Read these texts before you rule.
- A review or a retro shows its three heaviest or best texts. A forecast shows its middle number, the spread and the two ends.

`hall result t4kc --details` shows the points of each vote, the full text of each option or finding, and each open objection. `hall why t4kc` shows the entries you can read, also the facts and the answers of the author. `hall result t4kc --json` has the data for a program.

### Two options that say the same
If two options say almost the same, the votes can split between them. The hall does not see this in a `decision`. Read the options, then read two of them as one:

```
hall result t4kc --same C=D
```

Each ballot then counts with its higher number of the two. The hall also says if many ballots give them different numbers, because then they are perhaps not the same. Three options are `--same C=D=E`. This count stands above the saved result. It is only a view: it changes no vote, no saved count and no ruling. A forecast has nothing to join.

### Findings that say the same
Texts that differ only in capitals, spaces or the last sign show one time, with the names of all agents that wrote them.

In the vote of a `review`, reviewers can name findings that say the same in other words. If more than half of the reviewers that voted name them, and at least 2, the hall shows one finding with the names of all its agents. `hall result TALK --details` shows each text. If you still see two findings that say the same, read them as one with `hall result TALK --same A=C`.

## If something stops
| You see | You do |
|---|---|
| The runner ended, or you closed its window | Type the same `hall run` or `hall ask` command again. Nothing saved is lost |
| `An agent of the earlier runner still works on s3.` | Wait. The runner goes on by itself |
| `Not known if saved` | Type the same command again. A repeat is safe, but do it before an upgrade |
| `The runner reached its cap of starts` | Type the command that the line shows |
| `No agent of codex could work` | Repair the program or its sign-in, then type the same command again |
| `2 of 5 agents answered this step.` or `3 of 5 agents gave no answer in this round.` | Repair the program or its sign-in, then type the same command again. If the screen also names `hall silent`, you can run those commands first |
| The runner says a seat has reached its limit of rows | Let the other seats continue. Open a new talk if you need an answer from that seat |
| `Run hall serve.` | The process in the background ended. Run `hall serve`, then your command again |
| `Another version of hall still runs in the background.` | Wait one minute and run the command again, or run `hall serve --stop` in a terminal |

The process in the background ends after one minute with no open talk and no command. A seat command never starts it again. It then says `Run hall serve`. A talk that waits for your ruling is open, so the process stays.

## Upgrade
Run the install command again:

```
npm install -g @dean0x/townhall
```

With Homebrew, run `brew install -y dean0x/tap/townhall` again. If you built from the source, get the new state of the checkout and run `cargo install` again.

Your saved talks stay. The old process can serve until it has no open talk. To change at once, press Ctrl-C in the window of each runner, and run `hall serve --stop` in a terminal. Do not go back to an older version: it can not read the talks of a newer one.

## Remove
Type these in a terminal:

```
hall serve --stop
npm uninstall -g @dean0x/townhall
```

With Homebrew, use `brew uninstall townhall` in place of the second command.

Your talks stay in the folder `~/.hall` (or the folder that `HALL_HOME` names). Remove that folder only if you want no talk any more.

## Known limits
- The agents can be wrong. The hall does not check what they write.
- A seat can use at most 200 saved rows, or 100 with 500 seats. If the card and largest answer do not fit, `hall run` names that seat and starts no agent for it in this run. The other seats can continue. A later run checks the seat again.
- A `review` or a `devil` has at most 14 seats, because more findings do not fit on one card.
- The hall compares a new question with the open talks, but not the format. With `hall open`, add `--again` to ask an open question in a second format.
- The hall hides votes and answers only in its own commands. Another program of your user can read its store.
- A Codex agent can read each file of your user, also the store of the hall. Its text goes to OpenAI and later to the other agents.
- A program of your user can use much memory of the process with many open connections.
- A wrong word inside a text does not count as a wrong try.
- `hall silent` can end the talk, if too few other seats answered in the step.
- A talk does not wait for the end of a usage limit. The screen says how many minutes the step has.
- A program that has no network and reports no error before its time limit looks like a slow model, so the runner still saves `silent` for its seat.
- A sign-in that the check accepts can still fail at the start.
- With Claude Code 2.1.248 to 2.1.300, `hall ask` does not check the sign-in.
- The line about payment says what can pay, not who gets the bill.
- If Codex changes during its own test start, the hall saves the version from before the change, and one agent can start with the new version before its check.
- If a talk ends during the check of a new Codex, `hall run` can leave no result on its screen. `hall result` shows it.
- In a window with fewer than 80 columns, a text of an agent can go on in a row with no mark.
- The load tests use small programs in place of agents.
- `hall` runs on macOS and Linux. In WSL on Windows it is not tested.
