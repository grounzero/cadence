// SPDX-License-Identifier: GPL-3.0-or-later

//! Futility pruning skips a quiet move near the end of a search when the evaluation plus a margin
//! is still not above alpha. The counters these tests read never affect the search, so they can be
//! compared exactly.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::{Move, START_FEN, generate_legal};
use cadence_engine::eval;
use cadence_engine::score::{self, MATE_IN_MAX_PLY, Score, is_decisive, mate_in, mated_in, points};
use cadence_engine::search::{
    Learned, Limits, futile_node, futility_margin, futility_skips, margin_eval,
    reverse_futility_margin,
};
use cadence_engine::transposition_table::Bound;
use cadence_engine::tune::Tunables;
use support::{board, table};

/// The handcrafted evaluation's parameters, because every search here scores with that evaluation.
const HCE: &Tunables = &Tunables::HCE;

/// Depth 7 is the first at which every position here skips a move. One ply more leaves room for the
/// search to change without leaving the test nothing to check.
const GATE_DEPTH: u32 = 8;

// No piece here can simply be taken, so the static evaluation is a fair reading of the position.
use support::MIDDLEGAME;

/// White is three queens down, so every quiet move looks futile, but Ra8 is a quiet check that
/// mates by force. White takes each queen that blocks it with check again.
const QUIET_MATE: &str = "6k1/5ppp/8/8/8/8/1qqq4/R5K1 w - - 0 1";

/// Returns the score, then how many nodes the margin admitted, how many moves it skipped and how
/// many it kept because they give check.
fn one_node(fen: &str, depth: u32, alpha: Score) -> (Score, u64, u64, u64) {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut b = support::position(fen);
    let mut s = support::search(Limits::depth(depth), &stop, &tt);
    let score = s.node_window(&mut b, depth, 0, alpha, score::above(alpha));
    (
        score,
        s.futility_nodes(),
        s.futility_skipped(),
        s.futility_kept_check(),
    )
}

/// At depth 1 every child is a quiescence search or is in check, and neither uses this rule, so the
/// counters show the root alone. Moving alpha by one centipawn across the margin must switch the
/// rule on and off, which a rule that depended on anything else would not do.
#[test]
fn the_margin_is_what_skips_the_move() {
    let eval = eval::evaluate(&board(MIDDLEGAME));
    let threshold = score::raised_by(eval, futility_margin(HCE, 1));

    let (_, nodes_at, skipped_at, _) = one_node(MIDDLEGAME, 1, threshold);
    assert_eq!(nodes_at, 1, "the margin did not admit the node at alpha");
    assert!(
        skipped_at > 0,
        "the node was admitted and not one quiet move was skipped"
    );

    let (_, nodes_below, skipped_below, _) = one_node(MIDDLEGAME, 1, score::below(threshold));
    assert_eq!(
        nodes_below, 0,
        "one centipawn below the margin the node was still admitted"
    );
    assert_eq!(
        skipped_below, 0,
        "one centipawn below the margin {skipped_below} moves were skipped"
    );
}

/// One centipawn decides each rule, so a margin widened the wrong way or by another amount fails.
#[test]
fn a_correction_of_either_sign_widens_both_margins_by_half_its_size() {
    let b = board(MIDDLEGAME);
    for toward in [100, -100] {
        // Learned afresh for each search, because a search changes what was learned.
        let learn = || {
            let mut learned = Learned::new();
            for _ in 0..1_000 {
                let left = toward - learned.corrhist_mut().correction_at(&b);
                learned.corrhist_mut().update_at(HCE, &b, left, 64);
            }
            learned
        };
        let correction = learn().corrhist_mut().correction_at(&b);
        assert!(correction.abs() >= 20, "only {correction} was learned");
        let counts = |alpha: Score| {
            let stop = AtomicBool::new(false);
            let tt = table();
            let mut s = support::search(Limits::depth(1), &stop, &tt);
            s.swap_learned(&mut learn());
            let _ = s.node_window(
                &mut support::position(MIDDLEGAME),
                1,
                0,
                alpha,
                score::above(alpha),
            );
            (s.reverse_futility_cutoffs(), s.futility_nodes())
        };
        let corrected = score::raised_by(eval::evaluate(&b), correction);
        let doubt = correction.abs() / 2;
        let cuts = score::lowered_by(corrected, reverse_futility_margin(HCE, 1) + doubt);
        assert_eq!(counts(score::below(cuts)).0, 1, "corrected by {correction}");
        assert_eq!(counts(cuts).0, 0, "corrected by {correction}");
        let skips = score::raised_by(corrected, futility_margin(HCE, 1) + doubt);
        assert_eq!(counts(skips).1, 1, "corrected by {correction}");
        assert_eq!(
            counts(score::below(skips)).1,
            0,
            "corrected by {correction}"
        );
    }
}

/// An open window means that the node is on the line the search will report, so no margin rule may
/// skip a move there. Alpha is where a null window does skip.
#[test]
fn an_open_window_is_never_futile() {
    let eval = eval::evaluate(&board(MIDDLEGAME));
    let threshold = score::raised_by(eval, futility_margin(HCE, 1));
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut b = support::position(MIDDLEGAME);
    let mut s = support::search(Limits::depth(1), &stop, &tt);
    let _ = s.node_window(&mut b, 1, 0, threshold, score::raised_by(threshold, 200));
    assert_eq!(s.futility_nodes(), 0, "an open window was admitted");
    assert_eq!(s.futility_skipped(), 0, "an open window skipped moves");
}

/// `futility_skips` never skips the first move, because a node that searched nothing would return
/// the placeholder it started from and not a score. The move loop has a check of its own too: it
/// skips nothing while every move so far loses by force.
#[test]
fn a_node_that_skips_everything_still_has_an_answer() {
    let eval = eval::evaluate(&board(MIDDLEGAME));
    let (score, nodes, skipped, _) = one_node(
        MIDDLEGAME,
        1,
        score::raised_by(eval, futility_margin(HCE, 1)),
    );
    assert_eq!(nodes, 1, "the node was not admitted");
    assert!(skipped > 0, "nothing was skipped");
    assert!(
        score > mated_in(0) && score < mate_in(0),
        "the node returned {score}, which is not a score a move produced"
    );
}

/// Both counts are needed, because the margin can admit a node where every move is exempt and
/// nothing is skipped.
#[test]
fn a_middlegame_search_skips_quiet_moves_near_the_horizon() {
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
            s.futility_nodes() > 0,
            "{fen}: depth {GATE_DEPTH} searched {} nodes and the margin admitted none",
            s.nodes()
        );
        assert!(
            s.futility_skipped() > 0,
            "{fen}: {} nodes admitted and not one quiet move skipped",
            s.futility_nodes()
        );
    }
}

/// The mate can only be found by searching a move that the margin would skip, so losing the
/// exemption for checks loses the mate. The other checks show that the rule was active.
#[test]
fn a_quiet_check_survives_the_margin_and_the_mate_is_found() {
    let b = board(QUIET_MATE);
    let eval = eval::evaluate(&b);
    let alpha = 0;
    assert!(
        futile_node(HCE, Some(eval), 3, points(alpha)),
        "the gate's own node is not futile: eval {eval} against alpha {alpha}"
    );

    let (score, nodes, skipped, kept) = one_node(QUIET_MATE, 3, points(alpha));
    assert!(
        score >= MATE_IN_MAX_PLY,
        "the mate was not found: {score}, {skipped} moves skipped"
    );
    assert!(nodes > 0, "the margin admitted no node");
    assert!(skipped > 0, "the rule was not live: nothing was skipped");
    assert!(
        kept > 0,
        "no move was kept for giving check, so the exemption decided nothing here"
    );
}

/// Black threatens mate with Qxg2, and the first move searched, Bxc2, allows it, so skipping the
/// quiet defences would report a mate that can be avoided. The skip count shows that the rule was
/// active once a defence had been searched.
#[test]
fn no_quiet_move_is_skipped_while_every_move_searched_is_mated() {
    let fen = "8/2k5/8/8/5nq1/8/2r2PPP/1B1N2K1 w - - 0 1";
    let eval = eval::evaluate(&board(fen));
    let alpha = score::raised_by(eval, futility_margin(HCE, 2));
    assert!(
        futile_node(HCE, Some(eval), 2, alpha),
        "the gate's own node is not futile: eval {eval} against alpha {alpha}"
    );

    let (score, nodes, skipped, _) = one_node(fen, 2, alpha);
    assert!(nodes > 0, "the margin admitted no node");
    assert!(skipped > 0, "the rule was not live: nothing was skipped");
    assert!(
        !is_decisive(score),
        "the node returned {score}, a mate the defences avoid"
    );
}

/// A node in check has no static evaluation, so `None` is what keeps the rule out, and there is no
/// separate condition to forget.
#[test]
fn a_node_in_check_is_never_futile() {
    for depth in 0..8 {
        for alpha in [-30_000, -100, 0, 100, 30_000] {
            assert!(
                !futile_node(HCE, None, depth, points(alpha)),
                "depth {depth} alpha {alpha}"
            );
        }
    }
}

#[test]
fn no_pruning_past_the_depth_limit() {
    // The gap is close to the widest the scale allows, so only the depth limit can be what refuses.
    let eval = -29_000;
    let alpha = 29_000;
    assert!(
        futile_node(HCE, Some(points(eval)), 3, points(alpha)),
        "depth three"
    );
    for depth in 4..64 {
        assert!(
            !futile_node(HCE, Some(points(eval)), depth, points(alpha)),
            "depth {depth}: the gap decided where the limit should have"
        );
    }
}

/// A mate score cannot be compared with a margin in centipawns, and with alpha at a mate a skipped
/// move could be a shorter mate.
#[test]
fn a_mate_alpha_refuses_the_margin() {
    for depth in 1..4 {
        for ply in 0..8 {
            assert!(
                !futile_node(HCE, Some(points(0)), depth, mate_in(ply)),
                "depth {depth}: mate in {ply}"
            );
            assert!(
                !futile_node(HCE, Some(points(0)), depth, mated_in(ply)),
                "depth {depth}: mated in {ply}"
            );
        }
    }
}

/// The margin grows by the same amount for each ply, because the material a search can win grows
/// with the number of moves it makes.
#[test]
fn the_margin_is_the_documented_margin() {
    assert_eq!(futility_margin(HCE, 1), 150);
    assert_eq!(futility_margin(HCE, 2), 300);
    assert_eq!(futility_margin(HCE, 3), 450);
    for depth in 1..8 {
        assert!(
            futility_margin(HCE, depth + 1) > futility_margin(HCE, depth),
            "depth {depth}: the margin did not grow"
        );
    }
}

/// Each check changes one thing about a move that would be skipped. The moves come from the
/// generator, so that `is_noisy` is tried on real ones.
#[test]
fn each_exemption_alone_keeps_the_move() {
    let quiet = generate_legal(&board(START_FEN))
        .iter()
        .find(|m| !m.is_noisy())
        .expect("the start position has a quiet move");
    assert!(
        futility_skips(true, quiet, 5),
        "no exemption in force and no skip"
    );
    assert!(!futility_skips(false, quiet, 5), "the node is not futile");
    assert!(!futility_skips(true, quiet, 0), "the node's first move");
    let noisy = generate_legal(&board(&support::standard_fen("kiwipete")))
        .iter()
        .find(|m| m.is_noisy())
        .expect("Kiwipete has a noisy move");
    assert!(!futility_skips(true, noisy, 5), "noisy");
    assert!(!futility_skips(true, Move::NULL, 0), "the null move");
}

/// An exact score always replaces the evaluation, and a bound only where it shows the evaluation to
/// be too low or too high. A mate or tablebase score never does, and in check there is no
/// evaluation to replace.
#[test]
fn the_margins_read_the_tables_score_where_its_bound_agrees() {
    let eval = Some(points(40));
    assert_eq!(margin_eval(eval, None), eval, "no entry");
    assert_eq!(
        margin_eval(eval, Some((points(90), Bound::Lower))),
        Some(points(90)),
        "a floor above"
    );
    assert_eq!(
        margin_eval(eval, Some((points(10), Bound::Lower))),
        eval,
        "a floor below"
    );
    assert_eq!(
        margin_eval(eval, Some((points(10), Bound::Upper))),
        Some(points(10)),
        "a ceiling below"
    );
    assert_eq!(
        margin_eval(eval, Some((points(90), Bound::Upper))),
        eval,
        "a ceiling above"
    );
    assert_eq!(
        margin_eval(eval, Some((points(-70), Bound::Exact))),
        Some(points(-70)),
        "exact"
    );
    assert_eq!(
        margin_eval(eval, Some((mate_in(3), Bound::Lower))),
        eval,
        "decisive"
    );
    assert_eq!(
        margin_eval(None, Some((points(90), Bound::Exact))),
        None,
        "in check"
    );
}
