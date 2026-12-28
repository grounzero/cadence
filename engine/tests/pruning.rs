// SPDX-License-Identifier: GPL-3.0-or-later

//! The null move lets the side to move pass, and cuts the node if its score is still at least beta.
//! With only king and pawns a pass can be better than any move, so it must not be tried there; the
//! counters that show this never affect the search, so they can be compared exactly.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::{START_FEN, generate_legal, parse_uci};
use cadence_engine::eval;
use cadence_engine::position::Position;
use cadence_engine::score::{self, Score, mated_in, points};
use cadence_engine::search::{
    Limits, futility_margin, pass_refused, reverse_futility_margin, see_quiet_skips,
    see_quiet_threshold,
};
use cadence_engine::transposition_table::Bound;
use cadence_engine::tune::Tunables;
use support::{PAWN_ENDGAMES, board, table};

/// Deep enough for many nodes where the rule applies, and shallow enough that no pawn of the
/// endgames promotes inside the main search.
const GATE_DEPTH: u32 = 6;

/// Both counts are needed, because a rule that is tried but never cuts does nothing.
#[test]
fn a_middlegame_search_prunes_through_the_null_move() {
    for fen in [START_FEN.to_string(), support::standard_fen("kiwipete")] {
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
            s.null_attempts() > 0,
            "{fen}: depth {GATE_DEPTH} searched {} nodes and never tried a null move",
            s.nodes()
        );
        assert!(
            s.null_cutoffs() > 0,
            "{fen}: {} null moves tried and not one cut",
            s.null_attempts()
        );
    }
}

/// The refusal count shows that some nodes met every other condition, so it was the check on
/// material that kept the null move out. Without that count, any position where the rule never
/// comes up would pass.
#[test]
fn a_pawn_endgame_refuses_the_null_move() {
    for fen in PAWN_ENDGAMES {
        let b0 = board(fen);
        for c in [cadence_core::Colour::White, cadence_core::Colour::Black] {
            let heavy = b0.by_colour(c)
                & !(b0.by_type(cadence_core::PieceType::Pawn)
                    | b0.by_type(cadence_core::PieceType::King));
            assert!(heavy.is_empty(), "{fen}: {c:?} holds more than pawns");
        }
        assert!(!generate_legal(&b0).is_empty(), "{fen}: no legal moves");

        let stop = AtomicBool::new(false);
        let tt = table();
        let mut b = Position::new(b0.duplicate());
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
            "{fen}: a pawn endgame tried the null move"
        );
        assert!(
            s.null_refused_by_material() > 0,
            "{fen}: the material guard never fired, so this tree presented \
             no case and the zero above covers nothing"
        );
    }
}

/// When the table says that a node scored below beta, a pass is unlikely to cut it, so the null
/// move is not tried.
#[test]
fn an_upper_bound_below_beta_refuses_the_null_move() {
    assert!(
        pass_refused(Some((points(-1), Bound::Upper)), points(0)),
        "below beta"
    );
    assert!(
        pass_refused(Some((points(-1), Bound::Exact)), points(0)),
        "exact below beta"
    );
    assert!(
        !pass_refused(Some((points(0), Bound::Upper)), points(0)),
        "at beta"
    );
    assert!(
        !pass_refused(Some((points(-1), Bound::Lower)), points(0)),
        "a lower bound"
    );
    assert!(!pass_refused(None, points(0)), "no entry");
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut b = support::position(&support::standard_fen("kiwipete"));
    let mut s = support::search(Limits::depth(GATE_DEPTH), &stop, &tt);
    let _ = s.run(&mut b, &mut Vec::new());
    assert!(
        s.null_refused_by_table() > 0,
        "kiwipete at depth {GATE_DEPTH} presented no node the table refuses"
    );
}

/// Whoever is to move here must leave its own pawn and lose it, so a pass would be better than any
/// move. A score in favour of the side to move would mean that the search had counted on passing.
#[test]
fn a_mutual_zugzwang_scores_against_the_side_to_move() {
    for side in ["w", "b"] {
        let fen = format!("8/8/8/3Kp3/4Pk2/8/8/8 {side} - - 0 1");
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
            s.reported_score() < points(0),
            "{fen}: the side to move scores {}, though either side loses its pawn",
            s.reported_score()
        );
    }
}

#[test]
fn a_quiet_move_may_lose_a_pawn_for_each_ply_of_depth() {
    for depth in 1..=5 {
        let least = -100 * i32::try_from(depth).expect("a small depth");
        assert_eq!(see_quiet_threshold(false, false, depth), Some(least));
    }
    assert_eq!(see_quiet_threshold(false, false, 6), None, "too deep");
    assert_eq!(see_quiet_threshold(false, true, 1), None, "a PV node");
    assert_eq!(see_quiet_threshold(true, false, 1), None, "in check");
    let b = board("k7/8/8/8/8/3p4/8/2NQK3 w - - 0 1");
    let legal = generate_legal(&b);
    for (uci, depth, want) in [
        ("c1e2", 1, true),
        ("c1e2", 2, false),
        ("d1e2", 5, true),
        ("d1c2", 5, true),
        ("d1d2", 1, false),
    ] {
        let m = parse_uci(&legal, uci).expect("a legal move");
        let least = see_quiet_threshold(false, false, depth).expect("a depth the rule acts at");
        assert_eq!(
            see_quiet_skips(least, &b, m),
            want,
            "{uci} at depth {depth}"
        );
    }
}

/// The checks it keeps are counted too, or the rule could be losing them unseen.
#[test]
fn a_middlegame_search_gives_up_quiet_moves_that_lose_material() {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut b = support::position(&support::standard_fen("kiwipete"));
    let mut s = support::search(Limits::depth(GATE_DEPTH), &stop, &tt);
    let _ = s.run(&mut b, &mut Vec::new());
    assert!(s.see_quiet_skipped() > 0, "no quiet move given up");
    assert!(s.see_quiet_kept_check() > 0, "no check kept");
    assert!(s.see_quiet_exchanges() > s.see_quiet_skipped() + s.see_quiet_kept_check());
}

struct OnePly {
    score: Score,
    skipped: u64,
}

fn searched_one_ply(fen: &str, above: i32, width: i32) -> OnePly {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut b = support::position(fen);
    let alpha = score::raised_by(eval::evaluate(&b), above);
    let mut s = support::search(Limits::depth(1), &stop, &tt);
    let score = s.node_window(&mut b, 1, 1, alpha, score::raised_by(alpha, width));
    OnePly {
        score,
        skipped: s.see_quiet_skipped(),
    }
}

/// Three moves lose the knight to a pawn, because the first move searched is never given up.
#[test]
fn a_losing_quiet_move_is_searched_in_check_and_at_a_pv_node() {
    const FREE: &str = "7k/8/8/8/1p6/4p3/8/KN6 w - - 0 1";
    const IN_CHECK: &str = "7k/8/3p1b2/2p5/1p6/5N2/8/KN6 w - - 0 1";
    // Any higher, and the futility margin would skip them instead.
    let above = futility_margin(&Tunables::HCE, 1) - 1;
    assert!(
        searched_one_ply(FREE, above, 1).skipped > 0,
        "the rule acts"
    );
    assert_eq!(searched_one_ply(FREE, above, 500).skipped, 0, "a PV node");
    assert_eq!(searched_one_ply(IN_CHECK, above, 1).skipped, 0, "in check");
}

/// Giving up the only move would leave the node without a score.
#[test]
fn an_only_move_is_searched_whatever_its_exchange_loses() {
    const FEN: &str = "7k/8/1b6/8/p7/2p3pp/2P5/N6K w - - 0 1";
    assert_eq!(generate_legal(&board(FEN)).len(), 1);
    let OnePly { score, skipped } = searched_one_ply(FEN, 50, 1);
    assert_eq!(skipped, 0);
    assert!(!score::is_decisive(score), "{score}");
}

/// The window is as low as the static margin allows, so that Black has to look for the mate.
#[test]
fn no_quiet_move_is_given_up_while_every_one_so_far_is_mated() {
    const FEN: &str = "k7/3p4/8/N2p4/1p6/1P4p1/p5P1/7K w - - 0 1";
    let least = -reverse_futility_margin(&Tunables::HCE, 1);
    let OnePly { score, skipped } = searched_one_ply(FEN, least, 1);
    assert_eq!((score, skipped), (mated_in(3), 0));
}
