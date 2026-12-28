// SPDX-License-Identifier: GPL-3.0-or-later

//! These tests cannot say that a move is good, only what needs no opponent to check: deepening,
//! repeatable node counts, mate scores, draws, limits and the `info` lines. The mates searched for
//! in `outcomes.rs` are proved by brute force, and those in `check_extension.rs` are written by
//! hand.

mod support;

#[path = "search/deepening.rs"]
mod deepening;

#[path = "search/outcomes.rs"]
mod outcomes;

#[path = "search/limits.rs"]
mod limits;

#[path = "search/check_extension.rs"]
mod check_extension;

#[path = "search/window.rs"]
mod window;

fn sample() -> Vec<String> {
    let mut out = support::standard_fens();
    out.extend(
        support::dfrc_arrays()
            .into_iter()
            .take(4)
            .map(|(_, _, f)| f),
    );
    out.extend(support::castling_fens().into_iter().take(4));
    out
}

/// Written out here and not imported, because a test that read the engine's own constant could not
/// see it change.
const EXTEND_WITHIN: usize = 2;

/// No check past `EXTEND_WITHIN` times the root depth is extended, which limits how long the
/// principal variation can be. A line that broke the cap without becoming the principal variation
/// would not be seen.
fn pv_bound(depth: u32) -> usize {
    (EXTEND_WITHIN + 1) * depth as usize - 1
}
