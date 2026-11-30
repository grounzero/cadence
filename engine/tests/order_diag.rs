// SPDX-License-Identifier: GPL-3.0-or-later

//! A diagnostic, not a gate: each bench position searched as the bench searches it, printing its
//! nodes and the search's reduction, pruning and cutoff counts.

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_engine::bench::{DEPTH, HASH_MB, positions};
use cadence_engine::position::Position;
use cadence_engine::search::{Limits, Search};
use cadence_engine::tt::Table;
use cadence_nnue::AnyNetwork;
use cadence_nnue::net::EMBEDDED;

fn read(net: Option<&AnyNetwork>) {
    let stop = AtomicBool::new(false);
    let tt = Table::new(HASH_MB).expect("a table");
    for (i, fen) in positions().into_iter().enumerate() {
        tt.clear();
        let board = Board::from_fen(fen).expect("a position");
        let mut pos = match net {
            Some(net) => Position::with_net(board, net.clone()),
            None => Position::new(board),
        };
        let mut s = Search::new(&stop, &tt);
        s.set_limits(Limits::depth(DEPTH));
        let best = s.run(&mut pos, &mut std::io::sink());
        let c = s.diag_cuts();
        println!(
            "ROW {} nodes {} best {} lmr {} research {} hless {} hmore {} lmpnodes {} lmpskip {} futskip {} nullt {} nullc {} pcs {} pcc {} iir {} sfirst {} scut {} cuts {} cutfirst {} cutquiet {} quietahead {} searchedahead {} debits {}",
            i + 1,
            s.nodes(),
            best.to_uci_chess960(),
            s.lmr_reductions(),
            s.lmr_researches(),
            s.history_reduced_less(),
            s.history_reduced_more(),
            s.lmp_nodes(),
            s.lmp_skipped(),
            s.futility_skipped(),
            s.null_attempts(),
            s.null_cutoffs(),
            s.probcut_searches(),
            s.probcut_cutoffs(),
            s.iir_nodes(),
            s.stored_first(),
            s.stored_first_cutoffs(),
            c[0],
            c[1],
            c[2],
            c[3],
            c[4],
            s.history_debits(),
        );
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

#[test]
#[ignore = "a diagnostic"]
fn order_with_the_net() {
    let net = AnyNetwork::shipped(EMBEDDED)
        .expect("a shipped net")
        .expect("it loads");
    on_big_stack(|| read(Some(&net)));
}

#[test]
#[ignore = "a diagnostic"]
fn order_with_the_handcrafted_evaluation() {
    on_big_stack(|| read(None));
}
