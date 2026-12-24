# AGENTS.md

Guidance for coding agents and people working in this repository.

## What this is
A single-binary BACnet/IP building simulator. It expands `config.yaml` into a few hundred virtual
devices and answers Who-Is, ReadProperty and ReadPropertyMultiple on one UDP socket (default
47808), with a terminal UI and a headless `--no-tui` mode. The worst failures are a panic on a
malformed datagram and a change to device or object ids that breaks configs built against it.

## Before you change anything
Read `REVIEWER.md`: it holds the rules a reviewer applies here. Treat every `INV-n` as a
constraint.

## Commands
- `cargo build --release --locked`: the build CI runs.
- `cargo test --locked`: all tests (CI adds `--release`).
- `cargo test --locked config::`: id assignment and the bundled config.
- `cargo test --locked bacnet_server::`: frame bounds, property and ReadPropertyMultiple encoding.
- `cargo run -- --no-tui -c config.yaml`: serves on UDP 47808.

## Delivery workflow

- Read `REVIEWER.md` before changing anything: it holds the rules a reviewer applies here.
- Every pull request body has three sections: Summary (what changed and why), Evidence (output
  from running something, not reasoning) and Merge danger (can it be undone by reverting, and
  who is affected if it is wrong).
- This repository is public. Put no customer name, host name, internal repository name or
  internal reasoning in code, commits, issues or pull requests.
- Automated agents never merge, enable auto-merge, push to the default branch or create
  release tags.

## Traps
- CI (`.github/workflows/release.yml`) runs only build and test. There is no format or lint gate,
  so nothing catches those issues for you.
- The order of `templates:` and `instances:` in `config.yaml` assigns device ids and object
  instances. Inserting or reordering renumbers everything after it; append instead.
- `config.yaml` is compiled into the binary as the default config (`DEFAULT_CONFIG` in
  `src/config.rs`), so editing it changes what every new install starts with.
- When no config exists the binary writes `config.yaml` into the working directory and reuses it
  on later runs, so a copy left in a scratch directory hides later changes to the bundled one.
- The same workflow builds release archives only on `v*` tags, which agents do not create. CI
  does not run on pull requests from forks.
