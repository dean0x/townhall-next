# Rules of this repo

`hall` lets 3 to 500 agents answer one question together. Two crates:

- `crates/hall-core`: the rules. It knows no disk, no socket and no clock. Times, seeds and keys come in as values.
- `crates/hall`: the program. It has the store, the process, the commands and the starter of agents.

## Code
- Errors are values. No `unwrap`, `expect` or `panic!` outside tests, and no unsafe code.
- `hall-core` takes only `serde`, `toml` and `blake3`. `clippy.toml` in its folder forbids disk, socket and clock.
- `hall` takes no package for HTTP, TLS or arguments. The lock file has at most 120 packages.
- Only the engine changes the state of a talk, and only from a saved entry.
- An agent reads "saved" only after the entry is on the disk.
- Text of an agent or a person goes through `hall_core::text` before it is printed. An argument of a program never holds it.
- A value of a format stands in the format file, not in the code.
- Each loop that waits has a limit.

## Tests
- Test what a user or an agent can see. A test that can not fail is not a test.
- A test that starts a program ends it. It never touches `~/.hall`.
- Tests with real models never run by default.
- Material in tests is invented. No text of a real talk enters this repo.

## Before a push
```
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```
Some tests run only on a Mac, because access lists and the sandbox exist only there. CI runs both on Linux and on macOS.

## This repo is public
Each push is public at once, also a branch and a commit text. No plan, report, private name or path of a computer enters it.

## Text
Short sentences in simple English. Each text that an agent reads names the next command.
