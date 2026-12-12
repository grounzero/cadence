// SPDX-License-Identifier: GPL-3.0-or-later

//! A scratch sweep of listed positions with the check extension's refusals counted, never merged.

use std::sync::atomic::{AtomicBool, Ordering};

use cadence_core::position::Board;
use cadence_engine::DIAG_EXT;
use cadence_engine::bench::{DEPTH, HASH_MB};
use cadence_engine::position::{Position, shipped_net};
use cadence_engine::search::{Limits, Search};
use cadence_engine::tt::Table;

#[test]
fn sweep() {
    let path = std::env::var("SWEEP_FENS").expect("SWEEP_FENS");
    let depth = std::env::var("SWEEP_DEPTH").map_or(DEPTH, |d| d.parse().expect("depth"));
    // A number, or `line` for the count in each line's second field.
    let nodes = std::env::var("SWEEP_NODES").ok();
    let text = std::fs::read_to_string(path).expect("the list");
    let lines: Vec<(String, Option<u64>)> = text
        .lines()
        .map(|l| {
            let mut f = l.split('|');
            let fen = f.next().unwrap_or("").to_string();
            let own = f.next().and_then(|n| n.parse::<u64>().ok());
            let n = match nodes.as_deref() {
                Some("line") => own,
                Some(n) => Some(n.parse::<u64>().expect("nodes")),
                None => None,
            };
            (fen, n)
        })
        .collect();
    let run = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let stop = AtomicBool::new(false);
            let tt = Table::new(HASH_MB).expect("table");
            let net = shipped_net().expect("net");
            for (i, (fen, nodes)) in lines.iter().enumerate() {
                if fen.is_empty() {
                    continue;
                }
                tt.clear();
                for c in &DIAG_EXT {
                    c.store(0, Ordering::Relaxed);
                }
                let board = Board::from_fen(fen).expect("fen");
                let mut pos = Position::scored_by(board, net.clone());
                let mut search = Search::new(&stop, &tt);
                let limits = match *nodes {
                    Some(n) => Limits { nodes: Some(n), ..Limits::default() },
                    None => Limits::depth(depth),
                };
                search.set_limits(limits);
                let best = search.run(&mut pos, &mut std::io::sink());
                let [e, b, p] = &DIAG_EXT;
                println!(
                    "SWEEP {i} {} {} {} {} {} {fen}",
                    search.nodes(),
                    best.to_uci_chess960(),
                    e.load(Ordering::Relaxed),
                    b.load(Ordering::Relaxed),
                    p.load(Ordering::Relaxed)
                );
            }
        })
        .expect("thread");
    run.join().expect("join");
}
