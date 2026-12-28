# Ask a group of agents

You ask one question. 3 to 500 agents answer it together, and for a decision you can have the last word. This page helps you to choose a format, and shows one talk from its question to your ruling.

## Before you start
- You need one real question, a folder that the agents may read, and two windows of a terminal.
- Do not type the commands inside an agent program. The hall then sees an agent and refuses your order.
- `claude`, `codex` or both must be in your `PATH`, with your own login. The agents use your account.
- Put only the material for the question into the folder. A Codex agent can also read your other files. Add `--no-codex` if you do not want that.

Install the program from the checkout:

```
cargo install --path crates/hall --locked
```

## Choose a format
The format is the first word after `hall open`. `hall format` lists all seven, with their seats.

| Your question | Format | You get | Seats |
|---|---|---|---|
| Which way do we take? | `decision` | One option, and the view against it | 3 to 500 |
| What is wrong with this work? | `review` | A list of findings with their weight, and the answers of the author (`hall why` shows them) | 3 to 14 |
| What breaks this proposal? | `devil` | The same as `review`, but the agents have the order to attack | 3 to 14 |
| How many, or how long? | `forecast` | The middle number, the spread, and the reasons for the lowest and the highest number | 3 to 500 |
| Why did it fail? | `cause` | The most likely cause, and a test that can show it wrong | 3 to 50 |
| Which of these positions holds up? | `debate` | The strongest position, after each one had defenders | 4 to 12 |
| What do we change next time? | `retro` | A list of actions with their weight | 3 to 20 |

- In `review` and `devil`, the last seat is the author (in `devil`: the owner). With 5 seats, it is s5. This seat answers each finding and does not vote.
- With `hall run`, the last model of your command takes the last seat if you give a model for each seat. If another agent wrote the work, give one model less, and give that agent the `hall join` command of the last seat.
- `debate` needs one `--option` for each position: at least 2, and at most half of the seats. `decision` and `cause` can start with options, and the agents can add more. The other formats take none.
- Only `decision` takes `--ruling`.

### A large talk
- In a decision or a cause, at most 12 seats by lot propose options. Each different `--option` you give uses one of these places. All seats can still give facts and vote.
- The width is the number of agents that work at the same time. It is 5 for a talk up to 50 seats, and 16 for a larger one. Set it with `--width` at `hall open`, at most 50. `hall run` takes the width of the talk unless you set a width for that run.
- The width of the talk helps set the time limit of each step. A smaller width at `hall run` can leave too little time for all seats to answer.
- Each agent costs tokens. Before it starts them, `hall run` shows the largest number of starts. `--starts` sets a lower one.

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
1. **Open it.** You see its name. This page uses `t4kc`.
   ```
   hall open decision "Where should we keep the cache?" --option "On each computer" --option "On one server" --seats 7 --ruling
   ```
   With `--ruling` you have the last word, and 72 hours for it. Without it, the count alone decides.
2. **Start the agents.** The names after `--claude` are model names of Claude Code. `default` is the model that Codex selects itself.
   ```
   hall run t4kc --claude opus=2 --claude sonnet=2 --claude haiku=2 --codex default=1 --dir ./notes
   ```
   First you see the largest number of starts, the vendors that get the text, and the folder. Then you see one line for each step, with the seats that it waits for. A step that takes more than 30 seconds can get more lines. Only the first 5 seats with a fault in each step get lines. If an agent reports a tool that the hall does not permit, you always see a line for that seat. Add `--details` for all faults and a line for each saved, refused or late answer. At the end you see the number of starts, the tokens and the price that the programs reported, and then the short result.

   To stop the runner, press Ctrl-C. The runner saves answers it received before the stop.
3. **Watch it.** In the second window, type `hall watch t4kc --follow`. You see the steps, but no votes. Ctrl-C ends only this view.
4. **Change its direction, if you want.** Type this in the second window:
   ```
   hall order "It must work without a network." --talk t4kc
   ```
   If the hall saves your order after the first vote starts, a vote starts again. The answer names the step and how many votes no longer count. If `hall run` ended, start it again after a saved order. The hall refuses an order in the last 100 rows of a full talk, but still saves a close or a stop.
5. **Read the result.** It stands at the end of `hall run`. Use `hall result t4kc` to see the result again. The next section explains the views.
6. **Rule.** A ruling is your final decision. The count is advice: you can choose each option, or none. The last line of the result has the command for the present state of the talk.
   ```
   hall rule t4kc-o0 A --reason "Your reason"
   hall rule t4kc-o0 none --reason "Your reason"
   ```
7. **Look behind the count.** `hall why t4kc` shows the orders, the votes, who changed, and the facts that they name.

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
If two options say almost the same, the votes can split between them. The hall does not see this. Read the options, then read two of them as one:

```
hall result t4kc --same C=D
```

Each ballot then counts with its higher number of the two. The hall also says if many ballots give them different numbers, because then they are perhaps not the same. Three options are `--same C=D=E`. This count stands above the saved result. It is only a view: it changes no vote, no saved count and no ruling. A forecast has nothing to join.

## If something stops
| You see | You do |
|---|---|
| The runner ended, or you closed its window | Type the same `hall run` command again. Nothing saved is lost |
| `An agent of the earlier runner still works on s3.` | Wait. The runner goes on by itself |
| `Not known if saved` | Type the same command again. A repeat is safe, but do it before an upgrade |
| `The runner reached its cap of starts` | Type the command that the line shows |
| `No agent of codex could work` | Repair the program or its login, then type the same command again |
| The runner says a seat has reached its limit of rows | Let the other seats continue. Open a new talk if you need an answer from that seat |

## Upgrade
1. End the open commands. If a `hall open` did not say if it saved the talk, type it again now. After the upgrade, this repeat can open a second talk.
2. Press Ctrl-C in the window of each `hall run`.
3. Type `hall serve --stop` in a terminal. An agent can not do this. The new program and the old process do not work together.
4. Get the new state of the checkout, and install it with the command at the top of this page.
5. Type your `hall run` commands again.

Saved talks stay readable, and open talks go on. Do not go back to the older program: it says that a talk of the newer one is damaged.

## Known limits
- A seat can use at most 200 saved rows, or 100 with 500 seats. If the card and largest answer do not fit, `hall run` names that seat and starts no agent for it in this run. The other seats can continue. A later run checks the seat again.
- The hall hides votes and answers only in its own commands. Another program of your user can read its store.
- A review has at most 14 seats, because more findings do not fit on one card.
- The hall compares a new question with the open talks, but not the format. To ask an open question in a second format, add `--again`.
- The load tests use small programs in place of agents.
