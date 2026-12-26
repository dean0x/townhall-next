# Take a decision with agents

You ask one question. 3 to 50 agents answer it together, and you can have the last word. This page shows one talk from its question to your ruling.

## Before you start
- You need one real question, a folder that the agents may read, and two windows of a terminal.
- Do not type the commands inside an agent program. The hall then sees an agent and refuses your order.
- `claude`, `codex` or both must be in your `PATH`, with your own login. The agents use your account.
- Put only the material for the question into the folder. A Codex agent can also read your other files. Add `--no-codex` if you do not want that.

Install the program from the checkout:

```
cargo install --path crates/hall --locked
```

## One talk
1. **Open it.** You see its name. This page uses `t4kc`.
   ```
   hall open decision "Where should we keep the cache?" --option "On each computer" --option "On one server" --seats 7 --ruling
   ```
   With `--ruling` you have the last word, and 72 hours for it. Without it, the count alone decides. The agents can propose more options.
2. **Start the agents.** The names after `--claude` are model names of Claude Code. `default` is the model that Codex selects itself.
   ```
   hall run t4kc --claude opus=2 --claude sonnet=2 --claude haiku=2 --codex default=1 --dir ./notes
   ```
   First you see the largest number of starts, the vendors that get the text, and the folder. Then you see one line for each step, with the seats that it waits for. A step that takes more than 30 seconds can get more lines. At the end you see the number of starts, the tokens and the price that the programs reported. Add `--details` for a line for each saved, refused or late answer. A try with no answer always gets a line. No line shows the text of an answer.
3. **Watch it.** In the second window, type `hall watch t4kc --follow`. You see the steps, but no votes. Ctrl-C ends only this view.
4. **Change its direction, if you want.** Type this in the second window:
   ```
   hall order "It must work without a network." --talk t4kc
   ```
   If the first vote already started, a vote starts again. The answer then says which step it is and how many votes no longer count. The agents go on. If `hall run` ended, type its command again.
5. **Read the result.** Type `hall result t4kc`. The next section explains it.
6. **Rule.** A ruling is your final decision. The count is advice: you can choose each option, or none. The last line of the result has the command for the present state of the talk.
   ```
   hall rule t4kc-o0 A --reason "Your reason"
   hall rule t4kc-o0 none --reason "Your reason"
   ```
7. **Look behind the count.** `hall why t4kc` shows the orders, the votes, who changed, and the facts that they name.

## How to read the result
| Part | What it says |
|---|---|
| SUMMARY | The option at the top, how many ballots agree, how many prefer other options, the seats with no answer, and the objections that nobody answered. The hall counts this from the saved entries. No model writes it |
| VOTES | The average points of each option, from 0 to 10, in the first and the last vote. The best option of the last vote is first. Below the table you see the top options of each vote |
| OPTIONS | The text of each option, below its letter |
| VIEW AGAINST | The largest group of ballots that prefers another option, and the fact that these ballots name most often. If they name no fact, you see the reason of one of them, if there is one. The view of a smaller group is only a number in SUMMARY |
| OPEN OBJECTIONS | The text of each objection with no answer. Check these before you rule |

A line that starts with a mark such as `e19 s2 |` is the text of a seat: entry 19, from seat 2.

If two options say almost the same, the votes can split between them. The hall does not say this. Read the texts of the options before you trust the order.

`hall result t4kc --json` has the same data for a program.

## If something stops
| You see | You do |
|---|---|
| The runner ended, or you closed its window | Type the same `hall run` command again. Nothing saved is lost |
| `An agent of the earlier runner still works on s3.` | Wait. The runner goes on by itself |
| `Not known if saved` | Type the same command again. A repeat is safe |
| `The runner reached its cap of starts` | Type the command that the line shows |
| `No agent of codex could work` | Repair the program or its login, then type the same command again |
