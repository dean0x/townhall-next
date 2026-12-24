# hall

**In work, not ready for use.** There is no release, and each part can still change.

`hall` lets 3 to 50 agents take one decision together, on one computer:

- Each agent writes what it knows, proposes options and votes. The first vote is hidden from the others.
- A group discusses the objections. Then everybody votes again.
- A person can give an order in the middle. Votes from before the order no longer count.
- The result shows the count, the view against it, and who changed.

## What works today
- `hall serve` starts one private process that owns the state. It has no talk yet.
- `crates/hall-core` reads the format of a decision and the answers of agents.

## Build
You need [rustup](https://rustup.rs). It installs the Rust version that `rust-toolchain.toml` names.

```
cargo build --workspace --locked
cargo test --workspace --locked
```

The program runs on macOS and Linux.

## License
[MIT](LICENSE). To report a security problem, read [SECURITY.md](SECURITY.md).
