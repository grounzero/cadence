// SPDX-License-Identifier: GPL-3.0-or-later

//! A repetition one move away at the horizon, and a mate or stalemate at the last ply the stack
//! holds, each asked of the search as it stands.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::{MAX_PLY, generate_legal, parse_uci};
use cadence_engine::score::{DRAW, INFINITE, mated_in};
use cadence_engine::search::Limits;

/// White's king steps out and back while Black's steps aside, so Black, a queen down, can step
/// back into the first position. The main search one ply deep takes that draw; quiescence is asked
/// the same node.
#[test]
fn quiescence_takes_a_repetition_one_move_away() {
    let mut board = support::position("6k1/8/8/8/8/8/8/3Q2K1 w - - 0 1");
    for uci in ["g1h1", "g8h8", "h1g1"] {
        let m = parse_uci(&generate_legal(board.board()), uci).expect("a legal move");
        board.make_move(m);
    }
    assert!(board.board().has_upcoming_repetition());
    let stop = AtomicBool::new(false);
    let tt = support::table();
    let mut search = support::search(Limits::depth(1), &stop, &tt);
    let main = search.node_window(&mut board, 1, 3, -INFINITE, INFINITE);
    assert!(main >= DRAW, "the main search scored the node {main}");
    let tt = support::table();
    let mut search = support::search(Limits::depth(1), &stop, &tt);
    let horizon = search.node_window(&mut board, 0, 3, -INFINITE, INFINITE);
    println!("REPETITION main {main} quiescence {horizon}");
    assert!(
        horizon >= DRAW,
        "quiescence scored the node {horizon} with the repetition one move away"
    );
}

/// Checkmate and stalemate on the board at the last ply, asked of the main search and of
/// quiescence.
#[test]
fn the_last_ply_scores_mate_and_stalemate_as_they_are() {
    let stop = AtomicBool::new(false);
    let mut wrong = Vec::new();
    for (fen, value) in [
        ("7k/6Q1/6K1/8/8/8/8/8 b - - 0 1", mated_in(MAX_PLY)),
        ("7k/5Q2/6K1/8/8/8/8/8 b - - 0 1", DRAW),
    ] {
        for depth in [0, 1] {
            let tt = support::table();
            let mut search = support::search(Limits::depth(1), &stop, &tt);
            let mut board = support::position(fen);
            let got = search.node_window(&mut board, depth, MAX_PLY, -INFINITE, INFINITE);
            println!("LAST-PLY {fen} depth {depth}: {got}, the position's value {value}");
            if got != value {
                wrong.push(format!("{fen} at depth {depth}: {got}, not {value}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
