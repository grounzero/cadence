// SPDX-License-Identifier: GPL-3.0-or-later

//! A scratch reading of the bench's queen against a bare king, never merged.

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_engine::bench::{DEPTH, HASH_MB, positions};
use cadence_engine::position::{Position, shipped_net};
use cadence_engine::search::{Limits, Search};
use cadence_engine::tt::Table;

#[test]
fn queen_against_a_bare_king() {
    let fen = positions()[22];
    let run = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let stop = AtomicBool::new(false);
            let tt = Table::new(HASH_MB).expect("table");
            let board = Board::from_fen(fen).expect("fen");
            let mut pos = Position::scored_by(board, shipped_net().expect("net"));
            let mut search = Search::new(&stop, &tt);
            search.set_limits(Limits::depth(DEPTH));
            let mut out = Vec::new();
            let best = search.run(&mut pos, &mut out);
            print!("{}", String::from_utf8_lossy(&out));
            println!("RESULT fen {fen} depth {DEPTH} best {best:?} nodes {}", search.nodes());
            println!(
                "RESULT null attempts {} cutoffs {} refused_material {}",
                search.null_attempts(),
                search.null_cutoffs(),
                search.null_refused_by_material()
            );
            //TABLE
            println!(
                "RESULT lmr reductions {} researches {} pv_lessened {} cut_more {} history_less {} history_more {}",
                search.lmr_reductions(),
                search.lmr_researches(),
                search.lmr_pv_lessened(),
                search.lmr_cut_reduced_more(),
                search.history_reduced_less(),
                search.history_reduced_more()
            );
            println!(
                "RESULT rfp_cutoffs {} futility_nodes {} futility_skipped {} lmp_skipped {}",
                search.reverse_futility_cutoffs(),
                search.futility_nodes(),
                search.futility_skipped(),
                search.lmp_skipped()
            );
            println!(
                "RESULT stored_first {} stored_first_cutoffs {} static_evals {} table_evals {}",
                search.stored_first(),
                search.stored_first_cutoffs(),
                search.static_evals(),
                search.table_evals()
            );
        })
        .expect("thread");
    run.join().expect("join");
}
