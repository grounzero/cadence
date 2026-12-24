// SPDX-License-Identifier: GPL-3.0-or-later

//! Internal iterative reductions search a node less deeply when the table has no move for it,
//! unless the node is on the principal variation or in check. The counter these tests read never
//! affects the search, so it can be compared exactly.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::{Move, generate_legal};
use cadence_engine::score::{INFINITE, Score, points};
use cadence_engine::search::{Limits, iir_reduction};
use cadence_engine::transposition_table::Bound;
use cadence_engine::tune::Tunables;
use support::{PAWN_ENDGAMES, table};

/// The handcrafted evaluation's parameters, which are never tuned, so the exact figures below stay
/// true.
const HCE: &Tunables = &Tunables::HCE;

/// Written out again and not imported, so that changing either value in the engine fails here.
const THRESHOLD: u32 = 4;
const AMOUNT: u32 = 2;

/// No move gives check in the first two plies, so no line is extended and only the root is deep
/// enough for the rule.
const NO_CHECKS: &str = PAWN_ENDGAMES[0];

// A quiet middlegame in which one move gives check. A check costs no depth, so the node after it is
// searched at the root's own depth.
use support::MIDDLEGAME;

/// Far above the value of either position, so that no earlier rule cuts the root before this one is
/// reached.
const NULL_WINDOW: (Score, Score) = (points(2_000), points(2_001));
// The low bound is `-INFINITE`, written as a number because a constant cannot negate a score.
const FULL_WINDOW: (Score, Score) = (points(-32_001), INFINITE);

/// Returns the score, the nodes searched and how many of them the rule shortened. A `seed` is
/// stored at depth 0, so the table offers its move but never answers the node.
fn one_node(
    fen: &str,
    depth: u32,
    window: (Score, Score),
    seed: Option<Move>,
) -> (Score, u64, u64) {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut b = support::position(fen);
    if let Some(mv) = seed {
        tt.store(b.key(), mv, 0, 0, Bound::Upper);
    }
    let mut s = support::search(Limits::depth(depth), &stop, &tt);
    let score = s.node_window(&mut b, depth, 0, window.0, window.1);
    (score, s.nodes(), s.iir_nodes())
}

fn first_move(fen: &str) -> Move {
    generate_legal(&support::position(fen))
        .iter()
        .next()
        .expect("the position has a legal move")
}

/// `AMOUNT` is passed in here, so this does not show what a search uses. The next test does, by
/// comparing with a shallower root.
#[test]
fn the_arithmetic_is_the_exemptions_and_the_threshold() {
    for depth in 0..32 {
        for pv in [false, true] {
            for in_check in [false, true] {
                for has_tt_move in [false, true] {
                    let exempt = pv || in_check || has_tt_move || depth < THRESHOLD;
                    assert_eq!(
                        iir_reduction(HCE, depth, pv, in_check, has_tt_move, AMOUNT),
                        if exempt { 0 } else { AMOUNT },
                        "depth {depth}, pv {pv}, in check {in_check}, table move {has_tt_move}"
                    );
                }
            }
        }
    }
}

/// A root `AMOUNT` plies shallower is below the threshold and keeps its depth, so the shortened
/// root must match its score and its node count.
#[test]
fn a_non_pv_node_with_no_table_move_is_searched_as_a_shallower_node() {
    let (score, nodes, fired) = one_node(NO_CHECKS, THRESHOLD, NULL_WINDOW, None);
    let (shallow_score, shallow_nodes, shallow_fired) =
        one_node(NO_CHECKS, THRESHOLD - AMOUNT, NULL_WINDOW, None);
    assert_eq!(fired, 1, "the root kept its depth with no table move");
    assert_eq!(
        shallow_fired, 0,
        "a node below the threshold was searched shallower"
    );
    assert_eq!(
        (score, nodes),
        (shallow_score, shallow_nodes),
        "the shortened root did not search as the shallower one"
    );
}

#[test]
fn a_table_move_or_a_depth_below_the_threshold_keeps_the_depth() {
    let seed = Some(first_move(NO_CHECKS));
    let (_, _, with_move) = one_node(NO_CHECKS, THRESHOLD, NULL_WINDOW, seed);
    let (_, _, below) = one_node(NO_CHECKS, THRESHOLD - 1, NULL_WINDOW, None);
    assert_eq!(
        with_move, 0,
        "the root was searched shallower with a table move in hand"
    );
    assert_eq!(
        below, 0,
        "a node below the threshold was searched shallower"
    );
}

/// A null window does shorten this root, so only the full window can be what keeps its depth.
#[test]
fn a_pv_node_with_no_table_move_keeps_its_depth() {
    let (_, _, fired) = one_node(NO_CHECKS, THRESHOLD, FULL_WINDOW, None);
    assert_eq!(fired, 0, "a PV node was searched shallower");
}

/// The seeded table move keeps the root at its full depth. The node after the check has that depth
/// too and no table move, so only being in check can save it from the rule.
#[test]
fn a_checking_child_at_the_threshold_keeps_its_depth() {
    let seed = Some(first_move(MIDDLEGAME));
    let (_, _, fired) = one_node(MIDDLEGAME, THRESHOLD, NULL_WINDOW, seed);
    assert_eq!(fired, 0, "a node in check was searched shallower");
}

/// The transposition table's tests rely on this to search with no table, where no node has a table
/// move and every one would be shortened.
#[test]
fn a_reduction_set_to_zero_shortens_no_node() {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut b = support::position(MIDDLEGAME);
    let mut s = support::search(Limits::depth(8), &stop, &tt);
    s.set_iir_reduction(0);
    let _ = s.node_window(&mut b, 8, 0, FULL_WINDOW.0, FULL_WINDOW.1);
    assert_eq!(
        s.iir_nodes(),
        0,
        "a node was shortened by a reduction of zero"
    );
}

/// The limit of 100 is well under the measured count, so this fails only if the rule has almost
/// stopped applying.
#[test]
fn the_rule_is_not_inert_at_a_real_depth() {
    let (_, _, fired) = one_node(MIDDLEGAME, 8, FULL_WINDOW, None);
    assert!(
        fired > 100,
        "the rule fired at {fired} nodes of a depth-8 search"
    );
}

/// `set_iir_reduction` holds the amount below the threshold, so a shortened node always has a ply
/// left to search.
#[test]
fn any_amount_leaves_a_shortened_node_a_ply() {
    for plies in [THRESHOLD - 1, THRESHOLD, THRESHOLD + 1, u32::MAX] {
        let stop = AtomicBool::new(false);
        let tt = table();
        let mut b = support::position(NO_CHECKS);
        let mut s = support::search(Limits::depth(THRESHOLD), &stop, &tt);
        s.set_iir_reduction(plies);
        let _ = s.node_window(&mut b, THRESHOLD, 0, NULL_WINDOW.0, NULL_WINDOW.1);
        assert_eq!(
            s.iir_nodes(),
            1,
            "{plies} plies: the root was not shortened"
        );
    }
}
