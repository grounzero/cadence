// SPDX-License-Identifier: GPL-3.0-or-later

//! Correction history adjusts the static evaluation by how wrong it was in earlier positions with
//! the same pawns or pieces. These tests check its arithmetic and its limits, and only games can
//! show whether it makes the engine stronger.

use cadence_core::Colour;
use cadence_engine::continuation_history::{Frame, PIECE_TO};
use cadence_engine::correction_history::{
    CorrectionHistory, CorrectionKeys, GRAIN, MAX_CORRECTION,
};
use cadence_engine::tune::{Tunable, Tunables};

/// The handcrafted evaluation's parameters, which are never tuned, so the exact figures below stay
/// true.
const HCE: &Tunables = &Tunables::HCE;

fn max_delta() -> i32 {
    HCE.get(Tunable::CorrectionMaxDelta)
}

/// The most weight one observation can have, in 256ths.
fn max_weight() -> i32 {
    HCE.get(Tunable::CorrectionMaxWeight)
}

const KEY_A: u64 = 0x1234_5678_9abc_def0;
const KEY_B: u64 = 0x0fed_cba9_8765_4321;

/// The piece keys are made from the pawn key, so that `A` and `B` each stand for one position.
const A: CorrectionKeys = CorrectionKeys {
    pawn: KEY_A,
    non_pawn: [KEY_A.rotate_left(1), KEY_A.rotate_left(2)],
    last_moves: None,
};
const B: CorrectionKeys = CorrectionKeys {
    pawn: KEY_B,
    non_pawn: [KEY_B.rotate_left(1), KEY_B.rotate_left(2)],
    last_moves: None,
};

const LAST_MOVES: Option<u32> = Some(70 * PIECE_TO as u32 + 400);
const A_AFTER: CorrectionKeys = CorrectionKeys {
    last_moves: LAST_MOVES,
    ..A
};
const B_AFTER: CorrectionKeys = CorrectionKeys {
    last_moves: LAST_MOVES,
    ..B
};

/// With a grain of 1 a small correction would round away to nothing. A very large correction could
/// make an ordinary score look like a forced mate.
const _: () = assert!(GRAIN > 1);
const _: () = assert!(MAX_CORRECTION < 1000);

#[test]
fn a_fresh_table_corrects_by_nothing() {
    let t = CorrectionHistory::new();
    assert_eq!(t.correction(&A, Colour::White), 0);
    assert_eq!(t.correction(&A, Colour::Black), 0);
}

#[test]
fn one_observation_moves_the_entry_by_its_weight_and_no_further() {
    // An entry becomes `(entry * (256 - weight) + error * GRAIN * weight) / 256`, and here it
    // starts at zero with a weight of 1. Three tables each take the update, so the correction moves
    // three times as far.
    let mut t = CorrectionHistory::new();
    t.update(HCE, &A, Colour::White, 256, 0);
    assert_eq!(t.correction(&A, Colour::White), 3);

    // At the largest weight, each table moves a sixteenth of the way to the error.
    let mut t = CorrectionHistory::new();
    t.update(HCE, &A, Colour::White, 256, 64);
    assert_eq!(
        t.correction(&A, Colour::White),
        3 * 256 * max_weight() / 256
    );
}

#[test]
fn the_weight_rises_with_depth_and_then_stops() {
    let at = |depth: u32| {
        let mut t = CorrectionHistory::new();
        t.update(HCE, &A, Colour::White, max_delta(), depth);
        t.correction(&A, Colour::White)
    };
    let cap = max_weight().unsigned_abs();
    assert!(at(0) < at(4), "a deeper observation carries more weight");
    assert!(at(4) < at(cap), "and more again below the cap");
    assert_eq!(
        at(cap),
        at(1000),
        "the weight stops at the cap rather than growing with depth"
    );
}

#[test]
fn a_repeated_observation_converges_and_saturates() {
    let mut t = CorrectionHistory::new();
    for _ in 0..10_000 {
        t.update(HCE, &A, Colour::White, max_delta(), 64);
    }
    let held = t.correction(&A, Colour::White);
    assert_eq!(
        held, MAX_CORRECTION,
        "a correction is bounded whatever the stream says"
    );
    for _ in 0..10_000 {
        t.update(HCE, &A, Colour::White, -max_delta(), 64);
    }
    assert_eq!(t.correction(&A, Colour::White), -MAX_CORRECTION);
}

#[test]
fn a_delta_past_the_bound_is_clamped_rather_than_folded_whole() {
    let mut bounded = CorrectionHistory::new();
    let mut unbounded = CorrectionHistory::new();
    bounded.update(HCE, &A, Colour::White, max_delta(), 64);
    unbounded.update(HCE, &A, Colour::White, max_delta() * 100, 64);
    assert_eq!(
        bounded.correction(&A, Colour::White),
        unbounded.correction(&A, Colour::White),
        "a tactic is not an evaluation error and does not dominate the mean"
    );
}

#[test]
fn the_two_sides_do_not_share_a_slot() {
    let mut t = CorrectionHistory::new();
    t.update(HCE, &A, Colour::White, max_delta(), 64);
    assert!(t.correction(&A, Colour::White) > 0);
    assert_eq!(
        t.correction(&A, Colour::Black),
        0,
        "the evaluation is relative to the side to move, so the two halves are separate"
    );
}

#[test]
fn clearing_returns_it_to_fresh() {
    let mut t = CorrectionHistory::new();
    t.update(HCE, &A, Colour::White, max_delta(), 64);
    t.update(HCE, &B, Colour::Black, -max_delta(), 64);
    t.clear();
    assert_eq!(t.correction(&A, Colour::White), 0);
    assert_eq!(t.correction(&B, Colour::Black), 0);
}

#[test]
fn the_correction_is_reported_in_centipawns_and_the_grain_is_internal() {
    // `GRAIN` splits a centipawn into smaller units so that small errors add up inside the table,
    // and only whole centipawns leave it.
    let mut t = CorrectionHistory::new();
    for _ in 0..10_000 {
        t.update(HCE, &A, Colour::White, 10, 64);
    }
    let held = t.correction(&A, Colour::White);
    assert!(
        (27..=30).contains(&held),
        "each of three tables fed a constant ten converges to ten, less the truncation below"
    );
}

#[test]
fn the_fold_truncates_toward_zero_and_that_is_deliberate() {
    // Both divisions round toward zero, so each entry settles just short of ten and the three
    // together read 29 and not 30. The rule was measured with this rounding, so changing it would
    // need a new measurement.
    let mut t = CorrectionHistory::new();
    for _ in 0..10_000 {
        t.update(HCE, &A, Colour::White, 10, 64);
    }
    assert_eq!(
        t.correction(&A, Colour::White),
        29,
        "pin the bias so a later session reads it as a choice, not a bug"
    );
}

/// The pawns and the kings are the same here but the other pieces are not, so the position with
/// rooks must not read back the whole of the error learned with knights.
#[test]
fn an_error_learned_with_one_set_of_pieces_is_not_read_whole_with_another() {
    let knights = Board::from_fen("4k3/pp3ppp/2n5/8/8/2N5/PP3PPP/4K3 w - - 0 1").expect("a fen");
    let rooks = Board::from_fen("4k3/pp3ppp/2r5/8/8/2R5/PP3PPP/4K3 w - - 0 1").expect("a fen");
    assert_eq!(knights.pawn_key(), rooks.pawn_key(), "the same pawns");
    let mut t = CorrectionHistory::new();
    for _ in 0..10_000 {
        let left = 100 - t.correction_at(&knights);
        t.update_at(HCE, &knights, left, 64);
    }
    let (learned, read) = (t.correction_at(&knights), t.correction_at(&rooks));
    assert!(learned > 0, "the error was not learned with knights");
    assert!(
        read < learned,
        "rooks read {read} of the {learned} learned with knights"
    );
}

#[test]
fn a_side_s_key_moves_with_its_own_pieces_and_not_with_pawns_or_the_other_side() {
    let keys = |fen: &str| CorrectionKeys::of(&Board::from_fen(fen).expect("a fen"));
    let base = keys("4k3/pp3ppp/2n5/8/8/2N5/PP3PPP/4K3 w - - 0 1");
    let pawns = keys("4k3/p4ppp/1pn5/8/8/2N1P3/PP3P1P/4K3 w - - 0 1");
    let black = keys("4k3/pp3ppp/2r5/8/8/2N5/PP3PPP/4K3 w - - 0 1");
    let white = keys("4k3/pp3ppp/2n5/8/8/2N5/PP3PPP/3K4 w - - 0 1");
    let (w, b) = (Colour::White.index(), Colour::Black.index());
    assert_ne!(pawns.pawn, base.pawn);
    assert_eq!(
        pawns.non_pawn, base.non_pawn,
        "pawns move neither side's key"
    );
    assert_eq!(black.non_pawn[w], base.non_pawn[w]);
    assert_ne!(
        black.non_pawn[b], base.non_pawn[b],
        "a black knight became a rook"
    );
    assert_eq!(white.non_pawn[b], base.non_pawn[b]);
    assert_ne!(white.non_pawn[w], base.non_pawn[w], "the white king moved");
}

#[test]
fn two_move_orders_to_one_position_read_the_same_keys() {
    let reach = |moves: &[&str]| {
        let mut b = Board::from_fen(START_FEN).expect("the start");
        for uci in moves {
            let m = parse_uci(&generate_legal(&b), uci).expect("a legal move");
            b.play(m);
        }
        CorrectionKeys::of(&b)
    };
    assert_eq!(
        reach(&["g1f3", "g8f6", "b1c3", "b8c6"]),
        reach(&["b1c3", "b8c6", "g1f3", "g8f6"])
    );
}

#[test]
fn an_error_learned_after_two_moves_is_read_after_them_in_another_position() {
    let mut t = CorrectionHistory::new();
    for _ in 0..10_000 {
        t.update(HCE, &A_AFTER, Colour::White, 100, 64);
    }
    let read = t.correction(&B_AFTER, Colour::White);
    assert!((90..=100).contains(&read), "read {read} of the 100 learned");
    assert_eq!(
        t.correction(&B, Colour::White),
        0,
        "the same position after other moves"
    );
}

/// 127 points is the most an entry of 16 bits can hold.
#[test]
fn the_last_two_moves_correct_by_127_at_most() {
    let mut t = CorrectionHistory::new();
    let weight = u32::try_from(max_weight()).expect("a weight");
    for _ in 0..100_000 {
        t.update(HCE, &A_AFTER, Colour::White, max_delta(), weight);
    }
    assert_eq!(t.correction(&B_AFTER, Colour::White), 127);
    assert_eq!(t.correction(&A_AFTER, Colour::White), MAX_CORRECTION);
}

#[test]
fn the_last_two_moves_are_known_only_where_both_were_made() {
    let b = Board::from_fen(START_FEN).expect("the start");
    let frames: [Frame; 5] = [Some(10), Some(20), None, Some(30), Some(40)];
    let at = |ply| CorrectionKeys::on_path(&b, &frames, ply).last_moves;
    let row = PIECE_TO as u32;
    assert_eq!(at(2), Some(10 * row + 20));
    assert_eq!(at(5), Some(30 * row + 40));
    assert_eq!(at(0), None, "at the root");
    assert_eq!(at(1), None, "one ply from the root");
    assert_eq!(at(3), None, "just after a null move");
    assert_eq!(at(4), None, "two plies after it");
}

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_core::{START_FEN, generate_legal, parse_uci};
use cadence_engine::position::Position;
use cadence_engine::search::Limits;
use support::table;

/// Deep enough that the search writes and reads the table many times, and shallow enough to stay
/// quick.
const DEPTH: u32 = 8;

fn search_to(fen: &str, depth: u32) -> (u64, u64, u64) {
    let mut board = Position::new(Board::from_fen(fen).expect("a legal fen"));
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut s = support::search(Limits::depth(depth), &stop, &tt);
    s.run(&mut board, &mut std::io::sink());
    (s.nodes(), s.corrhist_updates(), s.corrhist_applied())
}

#[test]
fn the_search_both_writes_and_reads_the_table() {
    let (_, updates, applied) = search_to(START_FEN, DEPTH);
    assert!(updates > 0, "a search of this depth folds observations in");
    assert!(
        applied > 0,
        "and reads a non-zero correction back at some node, \
         or the table is write-only and the rule is inert"
    );
}

#[test]
fn a_search_is_still_a_function_of_the_position_and_the_depth() {
    // Each search starts from empty tables of its own, so the two must agree to the node, as two
    // runs of `bench` must.
    let a = search_to(START_FEN, DEPTH);
    let b = search_to(START_FEN, DEPTH);
    assert_eq!(a, b, "same position, same depth, same everything");
}

#[test]
fn the_correction_is_bounded_where_the_search_reads_it() {
    // A larger correction could push an ordinary score in among the mate scores.
    let mut t = CorrectionHistory::new();
    let deepest = max_weight().unsigned_abs();
    for _ in 0..100_000 {
        t.update(HCE, &A, Colour::White, max_delta(), deepest);
    }
    let c = t.correction(&A, Colour::White);
    assert!(c.abs() <= MAX_CORRECTION);
}
