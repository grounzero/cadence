// SPDX-License-Identifier: GPL-3.0-or-later

//! A scratch reading, never merged: which move each stop plays, over the bench positions cut at
//! node limits from 1,000 to 60,000.

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;

use crate::bench::positions;
use crate::position::Position;
use crate::search::{Limits, Search};
use crate::tt::Table;

#[test]
fn kept_moves_by_node_limit() {
    let tt = Table::new(16).expect("a table");
    let bands: [(u64, u64); 4] = [(1_000, 4_500), (5_000, 5_000), (5_500, 20_000), (20_500, 60_000)];
    let mut at_five = (0, 0, 0);
    for (lo, hi) in bands {
        let (mut stops, mut window, mut carried) = (0u32, 0u32, 0u32);
        let mut nodes = lo;
        while nodes <= hi {
            for fen in positions() {
                tt.clear();
                let stop = AtomicBool::new(false);
                let mut search = Search::new(&stop, &tt);
                search.set_limits(Limits {
                    nodes: Some(nodes),
                    ..Limits::default()
                });
                let mut board = Position::new(Board::from_fen(fen).expect("a bench position"));
                let best = search.run(&mut board, &mut std::io::sink());
                let Some(&(completed, _)) = search.run.roots.last() else {
                    continue;
                };
                if !search.run.aborted {
                    continue;
                }
                stops += 1;
                if best == completed {
                    continue;
                }
                let row = search.table.line(0).to_vec();
                if row.first() == Some(&best) {
                    window += 1;
                } else {
                    carried += 1;
                }
            }
            nodes += 500;
        }
        if lo == 5_000 {
            at_five = (stops, window, carried);
        }
        println!(
            "DIAG nodes {lo}..={hi}: stops {stops}, a later move from the window running {window}, carried {carried}"
        );
    }
    println!("DIAG at 5,000: {at_five:?}");
}
