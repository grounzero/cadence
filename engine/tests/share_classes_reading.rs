// SPDX-License-Identifier: GPL-3.0-or-later

//! A reading, not a gate: each completed iteration's share and the run it ends, over the bench
//! positions or fifty opening positions, with the shipped net or the handcrafted evaluation.

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_engine::position::Position;
use cadence_engine::search::{Limits, Search};
use cadence_engine::tt::Table;
use cadence_nnue::AnyNetwork;
use cadence_nnue::net::EMBEDDED;

const BOOK: [&str; 50] = [
    "r2qkbnr/1p1b1p1p/p1np2p1/2p1p3/2P5/P1NP1NP1/1P2PPBP/R1BQ1RK1 b kq - 0 1",
    "r2qk2r/ppp1bpp1/2nppn1p/7b/3PP3/4BN1P/PPPNBPP1/R2Q1RK1 w kq - 0 1",
    "rnbqkbnr/p5pp/8/1p1ppp2/1Pp5/P1PPP3/1B1N1PPP/R2QKBNR b KQkq - 0 1",
    "rnbqkbnr/ppp4p/4pp2/3p2p1/1P1P4/P4N1P/2P1PPP1/RNBQKB1R b KQkq - 0 1",
    "r1bq1rk1/pp1pbppp/2n1pn2/8/2BPP3/P1N2P2/1P4PP/R1BQK1NR b KQ - 0 1",
    "rnbq1rk1/ppp2ppp/3b1n2/4p3/2P1P3/2N2N2/PP1P2PP/R1BQKB1R w KQ - 0 1",
    "r1bqkb1r/pp2pppp/2n5/2pnP3/3p1B2/2PP1N2/PP3PPP/RN1QKB1R w KQkq - 0 1",
    "r2qkb1r/pbpp2pp/1pn2p1n/4p3/2P5/1P2PN2/PB1PBPPP/RN1Q1RK1 b kq - 0 1",
    "rn1q1rk1/pbppbppp/1p2p1n1/8/8/PP1PP3/RBPNNPPP/3QKB1R b K - 0 1",
    "r2qkb1r/pp2pppp/3p1n2/2pb4/4P3/3P1N2/PPP2PPP/R1BQK2R w KQkq - 0 1",
    "r1bqk2r/ppp2ppp/2nb1n2/1B1pp3/8/3PP1N1/PPP2PPP/RNBQ1RK1 b kq - 0 1",
    "rnbqkbnr/ppp1pp2/7p/3p4/3P2pP/2P1P3/PP3PP1/RNBQKBNR w KQkq - 0 1",
    "rn1qkbnr/pbpppppp/8/1p6/3P4/4PN2/PPPN1PPP/R1BQKB1R b KQkq - 0 1",
    "r1bq1rk1/ppp2ppp/1bnp4/3np3/1P2P3/P2P1N2/2P2PPP/RNBQ1RK1 w - - 0 1",
    "r1bqk1nr/ppp2ppp/2nb4/1B2p3/1P6/P3pN2/1BPP1PPP/RN1QK2R w KQkq - 0 1",
    "r3kbnr/ppqnpp1p/2pp2p1/8/3PP3/2N1BB2/PPP2PPP/R2QK2R w KQkq - 0 1",
    "r2qkbnr/pp1b1ppp/3pp3/2p5/2BnP3/2NP1N1P/PPP2PP1/R1BQK2R w KQkq - 0 1",
    "rnbqk1nr/ppp1bp1p/3p4/6p1/4Pp2/2P2N2/PP1PB1PP/RNBQK2R w KQkq - 0 1",
    "rnbqk2r/pp3ppp/2p2n2/3Pp1B1/2P5/P7/1PP2PPP/R2QKBNR b KQkq - 0 1",
    "r1bqkb1r/pppn1ppp/4pn2/6N1/2P5/3B4/PP3PPP/RNBQ1RK1 b kq - 0 1",
    "rnbqkb1r/p2p1pp1/2p2n1p/1p2p3/2B1P1PP/3P4/PPP2P2/RNBQK1NR w KQkq - 0 1",
    "rnbqk2r/pp2npbp/3p2p1/8/8/2P1PN2/PP1N1PPP/R1BQKB1R b KQkq - 0 1",
    "1rb1kbnr/pp1ppp1p/1qp3p1/8/3PP3/1P6/P1P2PPP/RN1QKBNR b KQk - 0 1",
    "r1b2rk1/ppppqppp/2nb1n2/4p3/8/1P2PN1P/PBPP1PP1/RN1QKB1R b KQ - 0 1",
    "rnbqkbnr/ppp5/3pp3/5p1p/3P2pP/2P1P1B1/PP1NNPP1/R2QKB1R b KQkq - 0 1",
    "r1bqkb1r/p3pppp/1pnp1n2/8/4P3/B2P1N2/PPP2PPP/RN1QKB1R b KQkq - 0 1",
    "r1bq1rk1/ppp2ppp/2n2n2/2bpp1N1/2P5/3P2P1/PP2PPBP/RNBQ1RK1 b - - 0 1",
    "rn1qkb1r/pppb2pp/4pn2/8/2B5/3P1Q2/PPP2PPP/RNB1K1NR b KQkq - 0 1",
    "r1bqkb1r/pp3p1p/3p1p2/2p1p3/3nP3/2NP1N1P/PPP2PP1/R2QKB1R w KQkq - 0 1",
    "r1bqkbnr/pp4pp/2n2p2/2p1p3/2B5/2P2N2/PP1PNPPP/R1BQ1RK1 b kq - 0 1",
    "r1bqk1nr/1p2bppp/p1n5/2pp4/5B2/P2P1N2/BPP2PPP/RN1QK2R b KQkq - 0 1",
    "r2qk2r/pp3ppp/2nb1n2/2pppb2/7N/2PP2PP/PP1NPPB1/R1BQK2R b KQkq - 0 1",
    "rnbqk2r/pppn1ppp/3b4/4p1P1/1P1p4/P6P/2PPPPB1/RNBQK1NR w KQkq - 0 1",
    "rnbqkbnr/ppp3p1/7p/3pR3/P4p1P/8/1PPPPPP1/1NBQKBNR b Kkq - 0 1",
    "rnbqk2r/pppnppbp/3p2p1/6P1/2PP4/4P2P/PP3P2/RNBQKBNR b KQkq - 0 1",
    "r2qk2r/ppp2ppp/2nbbn2/3pp3/P7/1P2P2P/1BPPBPP1/RN1QK1NR w KQkq - 0 1",
    "r1bqk2r/pppn1ppp/4pn2/3p4/1b6/4PN2/PBPPBPPP/RN1Q1RK1 w kq - 0 1",
    "rnbqk1nr/pp4pp/2pb4/3pp3/8/2N1BNP1/PPP1PP1P/R2QKB1R w KQkq - 0 1",
    "r1bqk2r/ppp2ppp/2n2n2/4p3/1b1pP3/3P4/PPPQNPPP/R1B1KBNR w KQkq - 0 1",
    "rnbqk2r/ppp3pp/3b1n2/3p1p2/1P2p3/P5PP/1BPPPPB1/RN1QK1NR w KQkq - 0 1",
    "rnb1k1nr/ppp1bppp/3p1q2/4p3/4P3/1P3NP1/PBPP1PBP/RN1QK2R b KQkq - 0 1",
    "r1bq1rk1/ppp2ppp/3b1n2/3p4/8/4PB2/PPP2PPP/RNBQK2R w KQ - 0 1",
    "r1bqk2r/ppp2nbp/2np1pp1/4p3/3PP3/2P2P2/PPB1N1PP/RNBQ1RK1 w kq - 0 1",
    "r1bq1rk1/pppp1ppp/2nb1n2/4p3/4PP2/2PP1NP1/PP5P/RNBQKB1R b KQ - 0 1",
    "r1bq1rk1/pp3ppp/2n1pn2/2bp4/3N4/2PBP2P/PP3PP1/RNBQK2R w KQ - 0 1",
    "r1bqkb1r/2p2ppp/p1np1n2/1p4B1/3NP3/2PB4/PP3PPP/RN1Q1RK1 b kq - 0 1",
    "r1bqk2r/ppp1npbp/2npp1p1/8/2BPPB2/2N2N2/PPP2PPP/R2QK2R w KQkq - 0 1",
    "rn1qk1nr/ppp1bp1p/3pb1p1/4p3/2PPP3/2N2N2/PP3PPP/R1BQKB1R b KQkq - 0 1",
    "rn1q1rk1/ppp2pbp/3p1np1/8/3pP1b1/2N3PP/PPP1NPB1/R1BQ1RK1 w - - 0 1",
    "rnbqkb1r/pp1p1ppp/2p1p3/8/6n1/2PP1N2/PP1NPPPP/R1BQKB1R w KQkq - 0 1",
];

fn read(net: Option<&AnyNetwork>, set: &str, depth: u32) {
    let stop = AtomicBool::new(false);
    let tt = Table::new(16).expect("a table");
    let fens: Vec<&str> = if set == "bench" {
        cadence_engine::bench::positions()
    } else {
        BOOK.to_vec()
    };
    for (i, fen) in fens.into_iter().enumerate() {
        tt.clear();
        let board = Board::from_fen(fen).expect("a position");
        let mut pos = match net {
            Some(net) => Position::with_net(board, net.clone()),
            None => Position::new(board),
        };
        let mut search = Search::new(&stop, &tt);
        search.set_limits(Limits::depth(depth));
        search.run(&mut pos, &mut std::io::sink());
        let roots = search.iteration_roots();
        let shares = search.iteration_shares();
        let legal = cadence_core::generate_legal(pos.board()).len();
        let mut run = 0;
        for (d, (&(mv, _), &share)) in roots.iter().zip(shares).enumerate() {
            let changed = d > 0 && roots[d - 1].0 != mv;
            run = if changed || d == 0 { 1 } else { run + 1 };
            println!(
                "CALL {set} {} legal {legal} depth {} run {run} share {share} changed {}",
                i + 1,
                d + 1,
                u8::from(changed)
            );
        }
        println!("NODES {set} {} {}", i + 1, search.nodes());
    }
}

fn on_big_stack(work: impl FnOnce() + Send) {
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn_scoped(s, work)
            .expect("a thread")
            .join()
            .expect("the reading");
    });
}

fn set() -> String {
    std::env::var("SHARE_SET").unwrap_or_else(|_| "bench".to_string())
}

fn depth() -> u32 {
    std::env::var("SHARE_DEPTH")
        .ok()
        .and_then(|d| d.parse().ok())
        .unwrap_or(16)
}

#[test]
#[ignore = "a reading"]
fn classes_with_the_net() {
    let net = AnyNetwork::shipped(EMBEDDED)
        .expect("a shipped net")
        .expect("it loads");
    on_big_stack(|| read(Some(&net), &set(), depth()));
}

#[test]
#[ignore = "a reading"]
fn classes_with_the_handcrafted_evaluation() {
    on_big_stack(|| read(None, &set(), depth()));
}
