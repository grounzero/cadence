// SPDX-License-Identifier: GPL-3.0-or-later

//! A scratch judge of a position's candidate moves by a deeper search after each, never merged.

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_core::{generate_legal, parse_uci};
use cadence_engine::bench::HASH_MB;
use cadence_engine::position::{Position, shipped_net};
use cadence_engine::search::{Limits, Search};
use cadence_engine::tt::Table;

#[test]
fn judge() {
    let path = std::env::var("JUDGE_FENS").expect("JUDGE_FENS");
    let scale: u64 = std::env::var("JUDGE_SCALE").map_or(4, |s| s.parse().expect("scale"));
    let text = std::fs::read_to_string(path).expect("the list");
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let run = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let stop = AtomicBool::new(false);
            let tt = Table::new(HASH_MB).expect("table");
            let net = shipped_net().expect("net");
            for (i, line) in lines.iter().enumerate() {
                let f: Vec<&str> = line.split('|').collect();
                if f.len() < 3 {
                    continue;
                }
                let nodes: u64 = f[1].parse().expect("nodes");
                let mut out = format!("JUDGE {i}");
                for mv in &f[2..] {
                    let mut board = Board::from_fen(f[0]).expect("fen");
                    let legal = generate_legal(&board);
                    let m = parse_uci(&legal, mv).expect("a legal move");
                    let _ = board.make_move(m);
                    tt.clear();
                    let mut pos = Position::scored_by(board, net.clone());
                    let mut search = Search::new(&stop, &tt);
                    search.set_limits(Limits { nodes: Some(nodes * scale), ..Limits::default() });
                    let _ = search.run(&mut pos, &mut std::io::sink());
                    out.push_str(&format!(" {mv} {} {}", -search.score(), search.completed_depth()));
                }
                println!("{out}");
            }
        })
        .expect("thread");
    run.join().expect("join");
}
