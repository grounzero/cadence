// SPDX-License-Identifier: GPL-3.0-or-later

//! A scratch sweep of queen against bare king positions at the bench's depth, never merged.

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_engine::bench::{DEPTH, HASH_MB};
use cadence_engine::position::{Position, shipped_net};
use cadence_engine::search::{Limits, Search};
use cadence_engine::tt::Table;

#[test]
fn queen_against_a_bare_king_sweep() {
    let path = std::env::var("KQK_FENS").expect("KQK_FENS");
    let text = std::fs::read_to_string(path).expect("the list");
    let fens: Vec<String> = text.lines().map(str::to_string).collect();
    let run = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let stop = AtomicBool::new(false);
            let tt = Table::new(HASH_MB).expect("table");
            let net = shipped_net().expect("net");
            for (i, fen) in fens.iter().enumerate() {
                tt.clear();
                let board = Board::from_fen(fen).expect("fen");
                let mut pos = Position::scored_by(board, net.clone());
                let mut search = Search::new(&stop, &tt);
                search.set_limits(Limits::depth(DEPTH));
                let _ = search.run(&mut pos, &mut std::io::sink());
                println!("SWEEP {i} {} {fen}", search.nodes());
            }
        })
        .expect("thread");
    run.join().expect("join");
}
