# hall

`hall` is a program for 3 to 50 agents that take one decision together, on one computer.

**In work, not ready for use.** There is no release, and each part can still change.

## What works today
- `hall serve` starts a private process. It has no commands to open or run a talk.
- `crates/hall-core` runs the rules for a decision with 3 to 50 seats. It reads answers, replays saved entries, and counts votes.
- The core renders seat cards, receipts, and views of the talk. The result shows the count and the view against it. The `why` view shows whose top options changed.

## Build
You need [rustup](https://rustup.rs). It installs the Rust version that `rust-toolchain.toml` names.

```
cargo build --workspace --locked
cargo test --workspace --locked
```

The program runs on macOS and Linux.

## License
[MIT](LICENSE). To report a security problem, read [SECURITY.md](SECURITY.md).
