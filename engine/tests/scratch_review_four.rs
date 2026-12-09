// SPDX-License-Identifier: GPL-3.0-or-later

//! A stopped iteration's better move, and a repetition at hand with alpha at the draw, each asked
//! of the search as it stands.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::{Move, generate_legal, parse_uci};
use cadence_engine::score::DRAW;
use cadence_engine::search::Limits;
use cadence_engine::tt::Bound;

/// Middlegames whose best move changes between iterations, and openings whose bait is refuted
/// deeper.
const FENS: [&str; 11] = [
    "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
    "r4rk1/1pp1qppp/p1np1n2/2b1p1B1/2B1P1b1/P1NP1N2/1PP1QPPP/R4RK1 w - - 0 10",
    "rnbqkb1r/1p2pppp/p2p1n2/8/3NP3/2N5/PPP2PPP/R1BQKB1R w KQkq - 0 6",
    "r1bqk1nr/pppp1ppp/2n5/2b1p3/2B1P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 4 4",
    "2rq1rk1/pb2bppp/1pn1pn2/8/2BP4/2N1PN2/PPQ2PPP/2R2RK1 w - - 4 14",
    "r1bq1rk1/pp2bppp/2n1pn2/3p4/2PP4/2N1PN2/PP3PPP/R1BQKB1R w KQ - 0 8",
    "rnbqkb1r/ppp2ppp/4pn2/3p4/2PP4/2N5/PP2PPPP/R1BQKBNR w KQkq - 0 4",
    "r1b2rk1/2q1bppp/p2p1n2/1p2p3/3nP3/1BN1BN2/PPP2PPP/R2QR1K1 w - - 0 13",
    "r1bqkb1r/pppn1ppp/5n2/3p2B1/3P4/2N5/PP2PPPP/R2QKBNR w KQkq - 0 6",
    "r1bqkbnr/2p2ppp/p2p4/1p6/3pP3/1B6/PPP2PPP/RNBQK2R w KQkq - 0 8",
    "r1bqkbnr/pppp1ppp/8/4p3/2BnP3/5N2/PPPP1PPP/RNBQK2R w KQkq - 4 4",
];

/// Each stop after a completed iteration is compared with that iteration searched alone to the
/// same depth; a stop that plays another move played the unfinished iteration's.
#[test]
fn a_stop_plays_the_unfinished_iteration_s_better_move_somewhere() {
    let (mut stops, mut differing, mut changed) = (0, 0, 0);
    for fen in FENS {
        let mut nodes = 2_000u64;
        for _ in 0..48 {
            let limits = Limits::parse(format!("nodes {nodes}").split_whitespace());
            let stopped = support::searched(&mut support::position(fen), limits);
            if stopped.depth >= 1 {
                stops += 1;
                let completed =
                    support::searched(&mut support::position(fen), Limits::depth(stopped.depth));
                let deeper = support::searched(
                    &mut support::position(fen),
                    Limits::depth(stopped.depth + 1),
                );
                if deeper.best != completed.best {
                    changed += 1;
                }
                if stopped.best != completed.best {
                    differing += 1;
                }
            }
            nodes += nodes / 10;
        }
    }
    println!(
        "STOPS {stops} stops after a completed iteration; at {changed} the next iteration's move \
         differs; {differing} played a move the completed iteration did not"
    );
    assert!(differing > 0, "no stop played the unfinished iteration's move");
}

/// Black, a queen down, can step back into the first position, so the node is worth at least the
/// draw. A table entry bounding it at -500 from above may not answer a window whose alpha is the
/// draw.
#[test]
fn a_repetition_at_hand_keeps_the_node_at_the_draw_when_alpha_is_the_draw() {
    let mut board = support::position("6k1/8/8/8/8/8/8/3Q2K1 w - - 0 1");
    for uci in ["g1h1", "g8h8", "h1g1"] {
        let m: Move = parse_uci(&generate_legal(board.board()), uci).expect("a legal move");
        board.make_move(m);
    }
    assert!(board.board().has_upcoming_repetition());
    let stop = AtomicBool::new(false);
    let tt = support::table();
    tt.store(board.board().key(), Move::NULL, -500, 20, Bound::Upper, false);
    let mut search = support::search(Limits::depth(1), &stop, &tt);
    let got = search.node_window(&mut board, 1, 3, DRAW, DRAW + 1);
    println!("REPETITION-ALPHA the node returned {got} in the window ({DRAW}, {})", DRAW + 1);
    assert!(got >= DRAW, "the node returned {got}, under the draw it can reach");
}
