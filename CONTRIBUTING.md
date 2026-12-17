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

[.github/workflows/ci.yml](.github/workflows/ci.yml) has the full set.

## What the checks expect

- **Every `.rs` file** starts with `// SPDX-License-Identifier: GPL-3.0-or-later` as its first line.
- **ASCII punctuation** in code, comments and Markdown: no em or en dashes, curly quotes or ellipsis
  characters.
- **Comments are at most two sentences.** Say the one thing the code cannot.
- **No planning references** in code, comments, test names or messages, such as task or step numbers.
  Write the condition instead ("revisit when the table is resized").
- **No first-person plural for the authors** in Markdown or commit messages: no "we", "us" or
  "our". Name who acts (the project, the maintainer, Cadence). Code is not read for this, where the
  word names the side to move.
- **No `unsafe`** in `core`, `engine` or `nnue`; they forbid it.
- **No new Markdown files.** The repository's Markdown files are a fixed list, and the boundary check
  refuses any other.
- **The bench.** A change that alters the search must change the node count on purpose. Its commit
  updates `bench.txt` to the new count, and its message ends with a line `Bench: <n>` giving that
  count. It also updates the lines of `bench-groups.txt` for the groups of positions it moved, and
  leaves the other lines as they are. Any other change leaves the counts alone.
- **Commit messages**:
  - a one-line subject saying what changed;
  - a line or two of body if needed;
  - no trailers other than `Bench:`. That rules out `Signed-off-by`, `Co-authored-by` and tool
    footers;
  - no links.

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
