# Contributing to Cadence

Thank you for helping. Bug reports, GUI and hardware reports and ideas go through the forms listed
under [Get involved](README.md#get-involved) in the README. This file is for pull requests.

Open an issue before anything larger than a small fix, so that the change can be agreed before you
spend time on it.

## Quick start

```sh
git clone https://github.com/grounzero/cadence.git
cd cadence
cargo xtask install-hooks
cargo build --release
cargo test --workspace
./target/release/cadence bench
```

The node count on the last line of `bench` must match `bench.txt`. The hooks run the boundary and punctuation checks
before each commit and check the message. Git does not copy hooks, so run `install-hooks` once in
every clone.

Before opening a pull request, run the checks CI runs:

```sh
cargo fmt --all -- --check
cargo fmt --manifest-path xtask/Cargo.toml -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo clippy --workspace -- -D warnings
cargo clippy --manifest-path xtask/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path xtask/Cargo.toml
cargo xtask check-headers
cargo xtask check-boundary
cargo xtask check-changelog
```

[.github/workflows/ci.yml](.github/workflows/ci.yml) has the full set, and
[installers.yml](.github/workflows/installers.yml) beside it tests the install scripts.

## Style

The hooks and CI enforce the house style (licence headers, ASCII punctuation, no `unsafe` outside
its crate, the fixed list of Markdown files) and say what to fix when they refuse something. Three
things to know before you start:

- **Commit messages:** a one-line subject saying what changed, a line or two of body if needed, no
  links, and no trailers other than `Bench:`. Without the hooks, CI refuses a message only after
  it is pushed.
- **Comments are at most two sentences,** saying the one thing the code cannot. No check reads this.
- **No planning references** such as task or step numbers in code, tests or messages. Write the
  condition instead ("revisit when the table is resized").

## The bench

A change that alters the search must change the node count on purpose. Its commit updates
`bench.txt` to the new count and the lines of `bench-groups.txt` for the groups it moved, and its
message ends with a line `Bench: <n>`. Any other change leaves the counts alone.

## How a change is judged

- **A change that is meant to make Cadence stronger is kept only if it wins a test against the current
  version** on OpenBench. The test is one change at a time, often thousands of games, and the project
  runs it.
- A search or evaluation change may therefore wait for a free slot, and most ideas that are tried do
  not pass.
- **A fix to how Cadence plays** is tested too, to show that it costs no strength.
- **A change that leaves the bench unchanged**, such as a refactor, needs review and CI, plus a speed
  check where it touches the search's inner loop.
- **Tools, builds, tests and documentation** need only review and CI.

## Data and training tools

These come from `cadence-tools` (in `tools/`) and `cadence-train` (in `train/`, outside the
workspace). Run any of them with `--help` for its options.

| Command | What it is for |
|---|---|
| `cadence-tools magics` | Finding the sliding-attack magic numbers. |
| `cadence-tools convert` | Turning game datasets into the trainer's records. |
| `cadence-tools forward` | Checking a network file's quantised evaluation. |
| `cadence-train run` | Training a network (needs a GPU). |
| `cadence-train validate` | Scoring saved checkpoints on the holdout (needs a GPU). |
| `cadence-train export` | Writing a checkpoint as a network file. |
| `cadence-train book` | Turning a tuning set into the trainer's records. |
| `cadence-train eval` | Printing a checkpoint's scores for positions (needs a GPU). |
| `cadence-train overfit` | Checking a training setup before a full run. |

## Terms

By opening a pull request, you agree that:

- **It is your own work, written for Cadence.** It is not copied, translated or adapted from another
  chess engine's code, whatever that code's licence. Ideas are welcome; code from elsewhere is not.
- **Nothing in it comes from the source code of an engine licensed under the AGPL.**
- **It is licensed under GPL-3.0-or-later**, like the rest of Cadence.
- **The maintainer reads every commit message, and the pull request's title, before merging.** Pull requests are merged with a merge
  commit, so your commits are published as you wrote them. If a message needs changing, you change it
  on your branch; the project does not rewrite your commits.
- **A pull request that looks derived from another engine's code is declined, without discussion of
  the code.** If you would like the idea considered, describe it in an
  [idea issue](https://github.com/grounzero/cadence/issues/new?template=idea.yml). It may then be
  studied and written independently.
- **Opening a pull request does not guarantee it is merged.**
