// SPDX-License-Identifier: GPL-3.0-or-later

mod support;

use std::sync::atomic::AtomicBool;

use cadence_engine::eval::evaluate;
use cadence_engine::score::{self, Score, TB_WIN_IN_MAX_PLY, mate_in, points};
use cadence_engine::search::{Limits, loss_allowed};
use support::{board, table};

const ROOK_FOR_PAWN: &str = "1r5k/8/8/8/8/1P6/2P2PPP/5N1K b - - 0 1";
const ROOK_FOR_PAWN_WITH_CHECK: &str = "1r5k/8/8/8/8/1P6/2P2PPP/1K3N2 b - - 0 1";
const QUEEN_FOR_KNIGHT_IN_CHECK: &str = "7k/8/8/8/6p1/5n2/8/3Q2K1 w - - 0 1";
const QUEEN_FOR_KNIGHT_AS_THE_ONLY_MOVE: &str = "6kq/6pN/6P1/8/8/8/8/K7 b - - 0 1";

fn above_every_quiet_move(fen: &str) -> Score {
    score::raised_by(evaluate(&board(fen)), 200)
}

fn skipped(fen: &str, depth: u32, alpha: Score, beta: Score) -> u64 {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut node = support::position(fen);
    let mut search = support::search(Limits::depth(depth), &stop, &tt);
    let _ = search.node_window(&mut node, depth, 1, alpha, beta);
    search.losing_captures_skipped()
}

#[test]
fn a_capture_may_lose_300_for_each_ply_at_depths_1_and_2() {
    let alpha = points(0);
    assert_eq!(loss_allowed(false, false, 1, alpha), Some(300));
    assert_eq!(loss_allowed(false, false, 2, alpha), Some(600));
    assert_eq!(loss_allowed(false, false, 3, alpha), None);
    assert_eq!(loss_allowed(true, false, 1, alpha), None, "in check");
    assert_eq!(loss_allowed(false, true, 1, alpha), None, "a PV node");
    for decided in [
        mate_in(9),
        -mate_in(9),
        TB_WIN_IN_MAX_PLY,
        -TB_WIN_IN_MAX_PLY,
    ] {
        assert_eq!(loss_allowed(false, false, 1, decided), None, "{decided}");
    }
}

#[test]
fn a_rook_given_for_a_pawn_is_skipped_at_depth_1_and_searched_at_depth_2() {
    let alpha = above_every_quiet_move(ROOK_FOR_PAWN);
    let beta = score::above(alpha);
    assert_eq!(skipped(ROOK_FOR_PAWN, 1, alpha, beta), 1);
    assert_eq!(skipped(ROOK_FOR_PAWN, 2, alpha, beta), 0);
}

#[test]
fn no_capture_is_skipped_at_a_pv_node_beside_a_tablebase_score_or_in_check() {
    let alpha = above_every_quiet_move(ROOK_FOR_PAWN);
    let wide = score::raised_by(alpha, 500);
    assert_eq!(skipped(ROOK_FOR_PAWN, 1, alpha, wide), 0, "a PV node");
    let won = TB_WIN_IN_MAX_PLY;
    let past = score::above(won);
    assert_eq!(skipped(ROOK_FOR_PAWN, 1, won, past), 0, "a tablebase alpha");
    let alpha = above_every_quiet_move(QUEEN_FOR_KNIGHT_IN_CHECK);
    let beta = score::above(alpha);
    let in_check = skipped(QUEEN_FOR_KNIGHT_IN_CHECK, 1, alpha, beta);
    assert_eq!(in_check, 0, "in check");
}

#[test]
fn a_losing_capture_that_gives_check_is_searched() {
    let alpha = above_every_quiet_move(ROOK_FOR_PAWN_WITH_CHECK);
    let beta = score::above(alpha);
    assert_eq!(skipped(ROOK_FOR_PAWN_WITH_CHECK, 1, alpha, beta), 0);
}

#[test]
fn the_first_move_is_searched_even_when_it_is_a_losing_capture() {
    let alpha = above_every_quiet_move(QUEEN_FOR_KNIGHT_AS_THE_ONLY_MOVE);
    let beta = score::above(alpha);
    assert_eq!(
        skipped(QUEEN_FOR_KNIGHT_AS_THE_ONLY_MOVE, 1, alpha, beta),
        0
    );
}
