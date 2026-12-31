// SPDX-License-Identifier: GPL-3.0-or-later

//! The null move lets the side to move pass, and cuts the node if its score is still at least beta.
//! With only king and pawns a pass can be better than any move, so it must not be tried there; the
//! counters that show this never affect the search, so they can be compared exactly.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::{START_FEN, generate_legal, parse_uci};
use cadence_engine::position::Position;
use cadence_engine::score::{self, Score, points};
use cadence_engine::search::{Limits, pass_refused};
use cadence_engine::transposition_table::Bound;
use support::{MIDDLEGAME, PAWN_ENDGAMES, board, table};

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

#[test]
fn no_null_move_is_tried_where_beta_is_a_forced_loss() {
    let attempts = |beta: Score| {
        let stop = AtomicBool::new(false);
        let tt = table();
        let mut b = support::position(MIDDLEGAME);
        let m = parse_uci(&generate_legal(&b), "h2h3").expect("a legal move");
        b.make_move(m);
        let mut s = support::search(Limits::depth(GATE_DEPTH), &stop, &tt);
        let _ = s.node_window(&mut b, GATE_DEPTH, 1, score::below(beta), beta);
        s.null_attempts()
    };
    assert!(attempts(points(-300)) > 0, "the control tried none");
    assert_eq!(attempts(score::mated_in(100)), 0);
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
