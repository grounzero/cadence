// SPDX-License-Identifier: GPL-3.0-or-later

//! Fixed-depth searches of bare-king endings, forced mates and bench middlegames, each printing its
//! nodes and score. Lines marked STORED read counters only the stored-move build has.

mod support;

use cadence_core::position::Board;
use cadence_engine::position::Position;
use cadence_engine::tt::Table;
use cadence_nnue::AnyNetwork;
use cadence_nnue::net::EMBEDDED;

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use cadence_engine::score;
use cadence_engine::search::Limits;

/// Enough for a few minutes of search, so a tree that explodes is cut and says so.
const NODE_CAP: u64 = 400_000_000;

/// With the net this build ships, as play searches; the handcrafted evaluation answers otherwise.
fn net_position(fen: &str) -> Position {
    let board = Board::from_fen(fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
    let net = AnyNetwork::shipped(EMBEDDED).expect("a build that ships a net");
    Position::with_net(board, net.expect("the shipped net loads"))
}

const CASES: &[(&str, &str, u32)] = &[
    ("KQ v K", "8/2k5/8/8/8/8/1Q6/K7 w - - 0 1", 16),
    ("KQ v K", "8/2k5/8/8/8/8/1Q6/K7 w - - 0 1", 17),
    ("KQ v K", "8/2k5/8/8/8/8/1Q6/K7 w - - 0 1", 18),
    ("KR v K", "8/2k5/8/8/8/8/1R6/K7 w - - 0 1", 20),
    ("KBN v K (bench 25)", "8/8/8/8/3k4/8/8/2BNK3 w - - 0 1", 18),
    ("mate in 2, two rooks", "8/7k/R7/8/8/8/8/1R4K1 w - - 0 1", 12),
    ("mate in 2, queen", "7k/8/5K2/8/8/8/8/Q7 w - - 0 1", 12),
    ("mate in 2, queen and bishop", "4r1k1/5ppp/8/3Q4/2B5/8/8/6K1 w - - 0 1", 12),
    ("mate in 3, two rooks", "R7/8/8/2K5/8/1R6/8/3k4 w - - 0 1", 12),
    ("mate in 3, two rooks", "5R2/8/8/8/5K2/k7/8/7R w - - 0 1", 12),
    ("bench 2", "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1", 15),
    ("bench 7", "r4rk1/1pp1qppp/p1np1n2/2b1p1B1/2B1P1b1/P1NP1N2/1PP1QPPP/R4RK1 w - - 0 10", 15),
    ("bench 10", "rnbqkb1r/ppp2ppp/4pn2/3p4/2PP4/2N5/PP2PPPP/R1BQKBNR w KQkq - 0 4", 15),
    ("bench 13", "rn1qkbnr/pp2pppp/2p5/3pPb2/3P4/8/PPP2PPP/RNBQKBNR w KQkq - 1 4", 15),
    ("bench 19", "2rq1rk1/pb2bppp/1pn1pn2/8/2BP4/2N1PN2/PPQ2PPP/2R2RK1 w - - 4 14", 15),
];

#[test]
#[ignore = "a diagnostic, run by hand"]
fn fixed_depths() {
    let stop = AtomicBool::new(false);
    for &(name, fen, depth) in CASES {
        let tt = Table::new(16).expect("a 16 MB table");
        let mut b = net_position(fen);
        let limits = Limits {
            nodes: Some(NODE_CAP),
            ..Limits::depth(depth)
        };
        let mut s = support::search(limits, &stop, &tt);
        let start = Instant::now();
        let best = s.run(&mut b, &mut std::io::sink());
        let ms = start.elapsed().as_millis();
        let capped = if s.nodes() >= NODE_CAP { " CAPPED" } else { "" };
        print!(
            "ROW | {name} | {depth} | {} | {} | {} | {} | {ms}{capped}",
            s.completed_depth(),
            s.nodes(),
            score::uci(s.score()),
            best.to_uci_chess960(),
        );
        print!(" | {} | {}", s.stored_first(), s.stored_first_cutoffs()); // STORED
        println!();
    }
}
