// SPDX-License-Identifier: GPL-3.0-or-later

//! No search gate can say a move is good; these pin what needs no opponent: deepening, determinism
//! to the node, mate distances, draws, limits and the `info` lines. Mate keys are checked by a
//! brute-force verifier here, so a wrong expected key fails this file rather than the engine.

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

/// The standard suite, four DFRC arrays and four castling-legality positions.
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

// ---------------------------------------------------------------------------
// Limits
// ---------------------------------------------------------------------------

/// Stated here, not imported: a gate reading the constant it checks cannot see it change.
const EXTEND_WITHIN: usize = 2;

/// No child past `EXTEND_WITHIN` times the root depth is extended, so the pv runs at most to this.
/// Necessary, not sufficient: a line breaking the cap without becoming the pv is invisible here.
fn pv_bound(depth: u32) -> usize {
    (EXTEND_WITHIN + 1) * depth as usize - 1
}
