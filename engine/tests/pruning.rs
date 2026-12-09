// SPDX-License-Identifier: GPL-3.0-or-later

//! The pruning happens, and a pawn-and-king side, where zugzwang lives, refuses it through a
//! counter that sees the material guard decide. The counters are on no decision path, so a
//! depth-limited search reads no clock and the assertions are exact.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::{START_FEN, generate_legal, parse_uci};
use cadence_engine::position::Position;
use cadence_engine::search::{Limits, pass_refused, see_quiet_skips, see_quiet_threshold};
use cadence_engine::tt::Bound;
use support::{PAWN_ENDGAMES, board, table};

/// Deep enough for plentiful null-window nodes above beta, shallow enough that no endgame pawn
/// promotes inside the main search.
const GATE_DEPTH: u32 = 6;

/// Attempts prove the conditions admit the null move somewhere real; cutoffs prove the reduced
/// search answers at or above beta. A rule never admitted passes neither, one never cutting only
/// the first.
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

/// Not one null move tried, and the refusal counter shows every other condition admitted it, so the
/// guard decided. Without that counter any quiet enough position passes.
#[test]
fn a_pawn_endgame_refuses_the_null_move() {
    for fen in PAWN_ENDGAMES {
        let b0 = board(fen);
        // The premise, asserted rather than trusted to the FEN string:
        // pawns and kings only, and the side to move has legal moves.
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

/// An entry whose score bounds the node from above below beta refuses the pass, and a middlegame
/// search meets such a node.
#[test]
fn an_upper_bound_below_beta_refuses_the_null_move() {
    assert!(pass_refused(Some((-1, Bound::Upper)), 0), "below beta");
    assert!(
        pass_refused(Some((-1, Bound::Exact)), 0),
        "exact below beta"
    );
    assert!(!pass_refused(Some((0, Bound::Upper)), 0), "at beta");
    assert!(!pass_refused(Some((-1, Bound::Lower)), 0), "a lower bound");
    assert!(!pass_refused(None, 0), "no entry");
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

/// Each pawn is held only by its king, and no king move keeps its guard, so whichever side is to
/// move gives its pawn up. A score that favours the side to move has misread the zugzwang.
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
            s.score() < 0,
            "{fen}: the side to move scores {}, though either side loses its pawn",
            s.score()
        );
    }
}

/// A quiet move is given up where its exchange loses more than 100 centipawns a ply of depth, to
/// depth 5 at a null window out of check; a middlegame search meets such a move.
#[test]
fn a_quiet_move_losing_its_exchange_is_given_up() {
    for depth in 1..=5 {
        assert_eq!(
            see_quiet_threshold(false, false, depth),
            Some(-100 * i32::try_from(depth).unwrap())
        );
    }
    assert_eq!(see_quiet_threshold(false, false, 6), None, "past the depth");
    assert_eq!(see_quiet_threshold(false, true, 1), None, "a full window");
    assert_eq!(see_quiet_threshold(true, false, 1), None, "in check");
    // The pawn on d3 takes on c2 and e2, and the king, queen and knight guard e2.
    let b = board("k7/8/8/8/8/3p4/8/2NQK3 w - - 0 1");
    let legal = generate_legal(&b);
    let mv = |uci: &str| parse_uci(&legal, uci).unwrap_or_else(|| panic!("no {uci}"));
    let at = |depth: u32, uci: &str, index: usize| {
        see_quiet_skips(see_quiet_threshold(false, false, depth), &b, mv(uci), index)
    };
    assert!(at(1, "c1e2", 1), "a knight for a pawn at depth 1");
    assert!(!at(2, "c1e2", 1), "200 lost is not below depth 2's 200");
    assert!(at(5, "d1e2", 1), "a queen for a pawn at depth 5");
    assert!(at(5, "d1c2", 1), "a queen for nothing at depth 5");
    assert!(!at(1, "d1d2", 1), "an even exchange");
    assert!(!at(1, "d1e2", 0), "the first move");
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut p = support::position(&support::standard_fen("kiwipete"));
    let mut s = support::search(Limits::depth(GATE_DEPTH), &stop, &tt);
    let _ = s.run(&mut p, &mut Vec::new());
    assert!(
        s.see_quiet_skipped() > 0,
        "kiwipete at depth {GATE_DEPTH} gave up no quiet move for its exchange"
    );
}
