// SPDX-License-Identifier: GPL-3.0-or-later

//! A scratch reading, never merged: how often the reach rule refuses a store the clock guard keeps.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use cadence_core::position::Board;

use crate::position::Position;
use crate::search::{Limits, Search};
use crate::tt::Table;

pub static MAIN: AtomicU64 = AtomicU64::new(0);
pub static QUIESCENCE: AtomicU64 = AtomicU64::new(0);

fn reset() {
    MAIN.store(0, Ordering::Relaxed);
    QUIESCENCE.store(0, Ordering::Relaxed);
}

fn report(what: &str, nodes: u64) {
    let (m, q) = (MAIN.load(Ordering::Relaxed), QUIESCENCE.load(Ordering::Relaxed));
    let per = |n: u64| n as f64 * 1e6 / nodes.max(1) as f64;
    println!(
        "DIAG {what}: {nodes} nodes, main refusals {m} ({:.4} per million), \
         quiescence refusals {q} ({:.4} per million)",
        per(m),
        per(q)
    );
}

fn sample(path: &str, nodes_each: u64) -> u64 {
    let net = crate::position::shipped_net().expect("the shipped net");
    let stop = AtomicBool::new(false);
    let tt = Table::new(16).expect("a table");
    let mut nodes = 0;
    for fen in std::fs::read_to_string(path).expect("the sample").lines() {
        let Ok(board) = Board::from_fen(fen.trim()) else {
            continue;
        };
        tt.clear();
        let mut pos = Position::scored_by(board, net.clone());
        let mut search = Search::new(&stop, &tt);
        search.set_limits(Limits {
            nodes: Some(nodes_each),
            ..Limits::default()
        });
        let _ = search.run(&mut pos, &mut std::io::sink());
        nodes += search.nodes();
    }
    nodes
}

#[test]
fn diag_fix() {
    reset();
    let bench = crate::bench::bench();
    report("bench, the shipped net", bench.nodes);
    reset();
    let handcrafted = crate::bench::handcrafted();
    report("bench, handcrafted", handcrafted.nodes);
    if let Ok(path) = std::env::var("CADENCE_DIAG_FENS") {
        let each: u64 = std::env::var("CADENCE_DIAG_NODES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(200_000);
        reset();
        let nodes = std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn(move || sample(&path, each))
            .expect("a thread")
            .join()
            .expect("the sample");
        report("gauntlet sample", nodes);
    }
}
