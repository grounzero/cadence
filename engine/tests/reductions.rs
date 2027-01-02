// SPDX-License-Identifier: GPL-3.0-or-later

//! Late move reductions search the moves late in a node's list less deeply, and search one again at
//! full depth when it beats alpha. The counters these tests read never affect the search, so they
//! can be compared exactly.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_core::{Move, START_FEN, generate_legal, parse_uci};
use cadence_engine::history::HISTORY_MAX;
use cadence_engine::search::{
    Limits, REDUCTION_INDEX, REDUCTION_PLY, cut_node_reduction, history_reduction, lmr_reduction,
    losing_capture, move_history, pv_reduction, reduced_depth, reduction,
};
use cadence_engine::static_exchange::see;
use cadence_engine::tune::Tunables;
use support::{board, table};

/// The handcrafted evaluation's parameters, which are never tuned, so the exact figures below stay
/// true.
const HCE: &Tunables = &Tunables::HCE;

/// Deep enough that some late moves beat alpha and are searched again, although the order is good.
/// At depth 8 this was counted 10, 1 and 45 times in the three positions.
const GATE_DEPTH: u32 = 8;

// A late move beats alpha more often in this position than in the start position or Kiwipete.
use support::MIDDLEGAME;

/// Reductions are expected in every position, but searches at full depth are counted over all three
/// together, because with a good order a late move hardly ever beats alpha.
#[test]
fn a_middlegame_search_reduces_late_moves_and_verifies_fail_highs() {
    let mut researches = 0;
    for fen in [
        START_FEN.to_string(),
        support::standard_fen("kiwipete"),
        MIDDLEGAME.to_string(),
    ] {
        let stop = AtomicBool::new(false);
        let tt = table();
        let mut b = support::position(&fen);
        assert!(!generate_legal(&b).is_empty(), "{fen}: no legal moves");
        let mut s = support::search(Limits::depth(GATE_DEPTH), &stop, &tt);
        let best = s.run(&mut b, &mut Vec::new());
        assert!(!best.is_null(), "{fen}: no move");
        assert_eq!(
            s.completed_depth(),
            GATE_DEPTH,
            "{fen}: the search did not complete depth {GATE_DEPTH}"
        );
        assert!(
            s.lmr_reductions() > 0,
            "{fen}: depth {GATE_DEPTH} searched {} nodes and never reduced a late move",
            s.nodes()
        );
        researches += s.lmr_researches();
    }
    assert!(
        researches > 0,
        "no reduced search in the set beat alpha and was re-searched at full depth"
    );
}

/// Below depth 3 a move is already at most one ply from the quiescence search, so it is not
/// reduced. Nor are the first three moves of a node, at any depth.
#[test]
fn no_reduction_below_the_thresholds() {
    for depth in 0..3 {
        for index in 0..64 {
            assert_eq!(
                lmr_reduction(HCE, depth, index),
                0,
                "depth {depth} index {index}"
            );
        }
    }
    for depth in 0..64 {
        for index in 0..3 {
            assert_eq!(
                lmr_reduction(HCE, depth, index),
                0,
                "depth {depth} index {index}"
            );
        }
    }
}

#[test]
fn the_reduction_is_monotone_past_the_thresholds() {
    for depth in 3..64 {
        for index in 3..128 {
            let r = lmr_reduction(HCE, depth, index);
            assert!(
                r >= REDUCTION_PLY,
                "depth {depth} index {index}: no reduction"
            );
            assert!(
                lmr_reduction(HCE, depth + 1, index) >= r,
                "depth {depth} index {index}: shrank with depth"
            );
            assert!(
                lmr_reduction(HCE, depth, index + 1) >= r,
                "depth {depth} index {index}: shrank with index"
            );
        }
    }
}

/// Each check changes one thing about a move that would be reduced. The moves come from the
/// generator, so that `is_noisy` is tried on real ones.
#[test]
fn each_exemption_alone_refuses_the_reduction() {
    let none = [Move::NULL; 2];
    let quiet = generate_legal(&board(START_FEN))
        .iter()
        .find(|m| !m.is_noisy())
        .expect("the start position has a quiet move");
    assert!(
        reduction(HCE, false, false, quiet, false, none, 8, 8) > 0,
        "no exemption in force and no reduction"
    );
    assert_eq!(
        reduction(HCE, true, false, quiet, false, none, 8, 8),
        0,
        "in check"
    );
    assert_eq!(
        reduction(HCE, false, true, quiet, false, none, 8, 8),
        0,
        "gives check"
    );
    assert_eq!(
        reduction(HCE, false, false, quiet, false, [quiet, Move::NULL], 8, 8),
        0,
        "killer, first slot"
    );
    assert_eq!(
        reduction(HCE, false, false, quiet, false, [Move::NULL, quiet], 8, 8),
        0,
        "killer, second slot"
    );
    let noisy = generate_legal(&board(&support::standard_fen("kiwipete")))
        .iter()
        .find(|m| m.is_noisy())
        .expect("Kiwipete has a noisy move");
    assert_eq!(
        reduction(HCE, false, false, noisy, false, none, 8, 8),
        0,
        "noisy"
    );
}

/// The formula rounds down the logarithms of the depth and the index, so its value changes only at
/// powers of two. Each row therefore needs only one index from each range between them.
#[test]
fn the_documented_table_is_the_table() {
    let table: [(u32, &[(usize, u32)]); 4] = [
        (3, &[(3, 1), (4, 1), (8, 1), (16, 2), (32, 2)]),
        (4, &[(3, 1), (4, 2), (8, 2), (16, 3), (32, 3)]),
        (8, &[(3, 1), (4, 2), (8, 3), (16, 4), (32, 4)]),
        (16, &[(3, 2), (4, 3), (8, 4), (16, 5), (32, 6)]),
    ];
    for (depth, cells) in table {
        for &(index, expected) in cells {
            assert_eq!(
                lmr_reduction(HCE, depth, index) / REDUCTION_PLY,
                expected,
                "depth {depth} index {index}"
            );
        }
    }
    // The last depth and index before a power of two must give the same reduction as the first of
    // their range.
    assert_eq!(lmr_reduction(HCE, 7, 7), lmr_reduction(HCE, 4, 4));
    assert_eq!(lmr_reduction(HCE, 15, 15), lmr_reduction(HCE, 8, 8));
}

#[test]
fn a_null_window_reduction_is_unchanged() {
    for r in 0..64 {
        assert_eq!(pv_reduction(r, false), r, "reduction {r}");
    }
}

#[test]
fn a_pv_move_takes_one_ply_less() {
    assert_eq!(pv_reduction(1, true), 0, "a reduction of one at a PV node");
    for r in 1..64 {
        assert_eq!(pv_reduction(r, true), r - 1, "reduction {r}");
    }
}

/// `reduction` returns 0 for a move that must not be reduced, so the PV term must leave a 0 as it
/// is.
#[test]
fn the_pv_term_never_creates_a_reduction() {
    let scores = [
        -HISTORY_MAX,
        -HISTORY_MAX / 4,
        -HISTORY_MAX / 16,
        -1,
        0,
        1,
        HISTORY_MAX / 16,
        HISTORY_MAX / 4,
        HISTORY_MAX,
    ];
    for base in (0..16 * REDUCTION_PLY).step_by(500) {
        for history in scores {
            let shifted = history_reduction(HCE, base, history);
            for pv in [false, true] {
                let r = pv_reduction(shifted, pv);
                assert!(
                    r <= shifted,
                    "base {base} history {history} pv {pv}: raised"
                );
                if shifted == 0 {
                    assert_eq!(r, 0, "base {base} history {history} pv {pv}: created");
                }
            }
        }
    }
}

/// The tests above call `pv_reduction` directly, so this shows that the search uses it.
#[test]
fn a_search_lessens_some_pv_reductions() {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut b = support::position(MIDDLEGAME);
    let mut s = support::search(Limits::depth(GATE_DEPTH), &stop, &tt);
    assert!(!s.run(&mut b, &mut Vec::new()).is_null(), "no move");
    assert!(
        s.lmr_pv_lessened() > 0,
        "depth {GATE_DEPTH} reduced {} late moves and lowered none at a PV node",
        s.lmr_reductions()
    );
}

/// `LOSING` is a queen taking a pawn that a pawn defends, `WINNING` a pawn taking a queen, and
/// `LEVEL` a knight taking a knight that a pawn defends.
const LOSING: (&str, &str) = ("4k3/8/2p5/3p4/8/8/3Q4/4K3 w - - 0 1", "d2d5");
const WINNING: (&str, &str) = ("4k3/8/8/3q4/4P3/8/8/4K3 w - - 0 1", "e4d5");
const LEVEL: (&str, &str) = ("4k3/8/2p5/3n4/8/4N3/8/4K3 w - - 0 1", "e3d5");

fn capture(case: (&str, &str)) -> (Board, Move) {
    let b = board(case.0);
    let m = parse_uci(&generate_legal(&b), case.1).expect("a legal capture");
    assert!(m.is_capture(), "{} is a capture", case.1);
    (b, m)
}

#[test]
fn a_capture_is_losing_by_its_exchange_and_its_index() {
    for (case, losing) in [(LOSING, true), (WINNING, false), (LEVEL, false)] {
        let (b, m) = capture(case);
        let lost = see(&b, m) < 0;
        assert_eq!(
            losing_capture(m, REDUCTION_INDEX, lost),
            losing,
            "{}",
            case.1
        );
        assert!(
            !losing_capture(m, REDUCTION_INDEX - 1, lost),
            "{} early",
            case.1
        );
    }
    let b = board(START_FEN);
    let quiet = generate_legal(&b)
        .iter()
        .find(|m| !m.is_noisy())
        .expect("a quiet move");
    assert!(
        !losing_capture(quiet, REDUCTION_INDEX, true),
        "a quiet move"
    );
}

/// Wherever a quiet move would be reduced at all, `reduction` takes one ply off a losing capture,
/// and nothing anywhere else.
#[test]
fn a_losing_capture_is_reduced_one_ply_where_a_quiet_move_would_be() {
    let (_, m) = capture(LOSING);
    let none = [Move::NULL; 2];
    for depth in 0..24 {
        for index in 0..64 {
            let quiet = REDUCTION_PLY * u32::from(lmr_reduction(HCE, depth, index) > 0);
            assert_eq!(
                reduction(HCE, false, false, m, true, none, depth, index),
                quiet,
                "depth {depth} index {index}"
            );
        }
    }
}

/// A capture that loses nothing is never reduced. One that loses material is still not reduced in
/// check or when it gives check.
#[test]
fn a_capture_keeps_its_exemptions_unless_it_loses() {
    let none = [Move::NULL; 2];
    for case in [LOSING, WINNING, LEVEL] {
        let (_, m) = capture(case);
        for (depth, index) in [(3, 3), (8, 8), (20, 40)] {
            assert_eq!(
                reduction(HCE, false, false, m, false, none, depth, index),
                0,
                "{}",
                case.1
            );
            assert_eq!(
                reduction(HCE, true, false, m, true, none, depth, index),
                0,
                "in check"
            );
            assert_eq!(
                reduction(HCE, false, true, m, true, none, depth, index),
                0,
                "gives check"
            );
        }
    }
}

/// The history table scores quiet moves only, so what it holds for a capture's squares says nothing
/// about the capture.
#[test]
fn a_capture_takes_no_history_shift() {
    let (_, capture) = capture(LOSING);
    let quiet = generate_legal(&board(START_FEN))
        .iter()
        .find(|m| !m.is_noisy())
        .expect("a quiet move");
    for history in [-HISTORY_MAX, -1, 0, 1, HISTORY_MAX] {
        assert_eq!(move_history(capture, history), 0, "a capture at {history}");
        assert_eq!(
            move_history(quiet, history),
            history,
            "a quiet move at {history}"
        );
    }
}

/// The tests above call `reduction` directly, so this shows that the search does reduce losing
/// captures.
#[test]
fn a_search_reduces_some_losing_captures() {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut b = support::position(MIDDLEGAME);
    let mut s = support::search(Limits::depth(GATE_DEPTH), &stop, &tt);
    assert!(!s.run(&mut b, &mut Vec::new()).is_null(), "no move");
    assert!(
        s.lmr_losing_captures() > 0,
        "depth {GATE_DEPTH} reduced {} late moves and no losing capture",
        s.lmr_reductions()
    );
}

#[test]
fn a_late_move_at_an_expected_cut_node_takes_one_ply_more() {
    for r in 1..16 {
        assert_eq!(cut_node_reduction(r, true), r + 1, "r {r}");
    }
}

/// `reduction` returns 0 for a move that must not be reduced, so the cut-node term must leave a 0
/// as it is.
#[test]
fn the_cut_node_term_leaves_other_nodes_and_never_creates_a_reduction() {
    for r in 0..16 {
        assert_eq!(cut_node_reduction(r, false), r, "r {r}");
    }
    assert_eq!(cut_node_reduction(0, true), 0);
}

/// The tests above call `cut_node_reduction` directly, so this shows that the search uses it.
#[test]
fn a_search_reduces_more_at_some_expected_cut_nodes() {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut b = support::position(MIDDLEGAME);
    let mut s = support::search(Limits::depth(GATE_DEPTH), &stop, &tt);
    assert!(!s.run(&mut b, &mut Vec::new()).is_null(), "no move");
    assert!(
        s.lmr_cut_reduced_more() > 0,
        "depth {GATE_DEPTH} reduced {} late moves and raised none at an expected cut node",
        s.lmr_reductions()
    );
}

/// However the terms add up, a reduced search must never go deeper than the move would have gone
/// without a reduction. Every depth, every move index and the whole range of history scores are
/// tried.
#[test]
fn a_reduced_search_never_runs_deeper_than_the_move_would_unreduced() {
    let max_depth = u32::try_from(cadence_core::MAX_PLY).unwrap();
    let step = usize::try_from(HISTORY_MAX / 16).unwrap();
    for depth in 1..=max_depth {
        // A reduced move gives no check, so its child is never extended.
        let child = depth - 1;
        for index in 0..cadence_core::MAX_MOVES {
            for history in (-HISTORY_MAX..=HISTORY_MAX).step_by(step) {
                for (pv, cut) in [(false, false), (false, true), (true, false)] {
                    let base = lmr_reduction(HCE, depth, index);
                    let r = cut_node_reduction(
                        pv_reduction(history_reduction(HCE, base, history), pv),
                        cut,
                    );
                    if r > 0 {
                        assert!(
                            reduced_depth(child, r) <= child,
                            "depth {depth}, index {index}, history {history}, pv {pv}, cut {cut}: \
                             reduced to {} from {child}",
                            reduced_depth(child, r)
                        );
                    }
                }
            }
        }
    }
}
