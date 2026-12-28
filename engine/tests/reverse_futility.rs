// SPDX-License-Identifier: GPL-3.0-or-later

//! Reverse futility pruning returns a node without searching it when the static evaluation beats
//! beta by a margin that grows with depth. The first test moves beta by one centipawn across that
//! margin, so nothing else can explain the change.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::START_FEN;
use cadence_engine::eval;
use cadence_engine::score::{self, Score, mate_in, mated_in, points};
use cadence_engine::search::{Limits, reverse_futile, reverse_futility_margin};
use cadence_engine::tune::Tunables;
use support::{PAWN_ENDGAMES, board, table};

/// Every search here scores with the handcrafted evaluation, so the margins read are the ones kept
/// for it.
const HCE: &Tunables = &Tunables::HCE;

/// From the start position the rule first acts at depth 8. One deeper leaves room for the tree to
/// change without breaking the test.
const GATE_DEPTH: u32 = 9;

// Nothing is en prise here, so the static evaluation is a fair reading of the position.
use support::MIDDLEGAME;

fn one_node(fen: &str, depth: u32, alpha: Score, beta: Score) -> (Score, u64, u64, u64) {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut b = support::position(fen);
    let mut s = support::search(Limits::depth(depth), &stop, &tt);
    let score = s.node_window(&mut b, depth, 0, alpha, beta);
    (
        score,
        s.nodes(),
        s.reverse_futility_cutoffs(),
        s.reverse_futility_refused_by_window(),
    )
}

/// At depth 1 every child is a quiescence search or is in check, and neither uses this rule, so the
/// counters speak for this node alone. Beta sits exactly on the margin, then one centipawn above
/// it.
#[test]
fn the_margin_is_what_returns_the_node() {
    let eval = eval::evaluate(&board(MIDDLEGAME));
    let beta = score::lowered_by(eval, reverse_futility_margin(HCE, 1));

    let (score, nodes, cutoffs, _) = one_node(MIDDLEGAME, 1, score::below(beta), beta);
    assert_eq!(cutoffs, 1, "the margin did not return the node at beta");
    assert_eq!(
        nodes, 1,
        "the node was returned on the margin and {nodes} nodes were searched"
    );
    assert_eq!(
        score,
        score::lowered_by(eval, reverse_futility_margin(HCE, 1)),
        "the node came back at something other than the bound the condition established"
    );

    let (_, nodes_above, cutoffs_above, _) = one_node(MIDDLEGAME, 1, beta, score::above(beta));
    assert_eq!(
        cutoffs_above, 0,
        "one centipawn above the margin the node was still returned"
    );
    assert!(
        nodes_above > 1,
        "one centipawn above the margin the node was still not searched"
    );
}

/// The rule returns a bound and not an exact score, so it must not cut a node on the principal
/// variation. Beta is the same as above and only the window is wider.
#[test]
fn a_full_window_node_that_clears_the_margin_is_searched() {
    let eval = eval::evaluate(&board(MIDDLEGAME));
    let beta = score::lowered_by(eval, reverse_futility_margin(HCE, 1));
    let (_, nodes, cutoffs, refused) = one_node(MIDDLEGAME, 1, score::lowered_by(beta, 100), beta);
    assert_eq!(cutoffs, 0, "a full-window node was returned on the margin");
    assert_eq!(
        refused, 1,
        "the window refusal decided nothing here, so the zero above covers nothing"
    );
    assert!(nodes > 1, "the full-window node was not searched");
}

/// A node in check has no static evaluation, so `None` is what the rule is given there.
#[test]
fn a_node_in_check_is_never_returned() {
    for depth in 0..8 {
        for beta in [-30_000, -100, 0, 100, 30_000] {
            assert!(
                reverse_futile(HCE, None, depth, points(beta)).is_none(),
                "depth {depth} beta {beta}"
            );
        }
    }
}

/// A mate score is not on the centipawn scale, so no margin can be measured against it, and no
/// search has looked for the mate.
#[test]
fn a_mate_beta_refuses_the_margin() {
    for depth in 1..8 {
        for ply in 0..8 {
            assert!(
                reverse_futile(HCE, Some(points(30_000)), depth, mate_in(ply)).is_none(),
                "depth {depth}: mate in {ply}"
            );
            assert!(
                reverse_futile(HCE, Some(points(30_000)), depth, mated_in(ply)).is_none(),
                "depth {depth}: mated in {ply}"
            );
        }
    }
}

#[test]
fn the_margin_is_the_documented_margin() {
    assert_eq!(reverse_futility_margin(HCE, 1), 150);
    assert_eq!(reverse_futility_margin(HCE, 2), 300);
    assert_eq!(reverse_futility_margin(HCE, 3), 450);
    assert_eq!(reverse_futility_margin(HCE, 6), 900);
    for depth in 1..16 {
        assert!(
            reverse_futility_margin(HCE, depth + 1) > reverse_futility_margin(HCE, depth),
            "depth {depth}: the margin did not grow"
        );
    }
}

/// In some cases here the evaluation less the margin equals beta exactly, which would catch a
/// strict comparison. Returning the evaluation instead of beta would fail too.
#[test]
fn a_cut_returns_beta_where_the_margin_clears_it() {
    let mut fired = 0;
    for depth in 1..8 {
        for eval in [-2_000, -150, 0, 150, 450, 1_000, 5_000] {
            for beta in [-1_000, -150, 0, 150, 900] {
                let clears = eval - reverse_futility_margin(HCE, depth) >= beta;
                let cut = reverse_futile(HCE, Some(points(eval)), depth, points(beta));
                assert_eq!(
                    cut,
                    clears.then_some(points(beta)),
                    "depth {depth}, eval {eval}, beta {beta}"
                );
                fired += usize::from(clears);
            }
        }
    }
    assert!(
        fired > 20,
        "the sweep fired {fired} times and covers little"
    );
}

/// The rule has no depth limit of its own: the margin grows with depth until it is larger than the
/// lead. So ten times the lead must reach ten times as deep, which a fixed limit would not allow.
#[test]
fn the_margin_is_the_depth_limit() {
    // A lead of 600 centipawns pays for exactly four plies of margin.
    for depth in 1..=4 {
        assert!(
            reverse_futile(HCE, Some(points(600)), depth, points(0)).is_some(),
            "depth {depth}: 600 centipawns did not cover {} of margin",
            reverse_futility_margin(HCE, depth)
        );
    }
    for depth in 5..64 {
        assert!(
            reverse_futile(HCE, Some(points(600)), depth, points(0)).is_none(),
            "depth {depth}: the margin did not outrun a gap of 600"
        );
    }
    assert!(reverse_futile(HCE, Some(points(150)), 1, points(0)).is_some());
    assert!(reverse_futile(HCE, Some(points(150)), 2, points(0)).is_none());
    assert!(reverse_futile(HCE, Some(points(6_000)), 40, points(0)).is_some());
    assert!(reverse_futile(HCE, Some(points(6_000)), 41, points(0)).is_none());
}

/// The tests above ask one node or call the rule directly, so this one checks that a real search
/// uses it.
#[test]
fn a_middlegame_search_returns_nodes_on_the_margin() {
    for fen in [
        START_FEN.to_string(),
        support::standard_fen("kiwipete"),
        MIDDLEGAME.to_string(),
    ] {
        let stop = AtomicBool::new(false);
        let tt = table();
        let mut b = support::position(&fen);
        let mut s = support::search(Limits::depth(GATE_DEPTH), &stop, &tt);
        let best = s.run(&mut b, &mut Vec::new());
        assert!(!best.is_null(), "{fen}: no move");
        assert_eq!(
            s.completed_depth(),
            GATE_DEPTH,
            "{fen}: the search did not complete depth {GATE_DEPTH}"
        );
        assert!(
            s.reverse_futility_cutoffs() > 0,
            "{fen}: depth {GATE_DEPTH} searched {} nodes and the margin returned none",
            s.nodes()
        );
    }
}

/// Unlike the null move, this rule does not pass the turn, so it does not ask whether the side has
/// more than pawns. `tests/pruning.rs` asserts that the null move is never tried in these
/// positions, and this test fails if that check is copied here.
#[test]
fn a_pawn_endgame_takes_the_margin_where_the_null_move_refuses_it() {
    for fen in PAWN_ENDGAMES {
        let stop = AtomicBool::new(false);
        let tt = table();
        let mut b = support::position(fen);
        let mut s = support::search(Limits::depth(GATE_DEPTH), &stop, &tt);
        let _ = s.run(&mut b, &mut Vec::new());
        assert_eq!(
            s.completed_depth(),
            GATE_DEPTH,
            "{fen}: the search did not complete depth {GATE_DEPTH}"
        );
        assert_eq!(
            s.null_attempts(),
            0,
            "{fen}: the premise moved, and the null move now runs here"
        );
        assert!(
            s.reverse_futility_cutoffs() > 0,
            "{fen}: the margin returned no node in a tree the null move refuses entirely"
        );
    }
}
