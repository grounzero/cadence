// SPDX-License-Identifier: GPL-3.0-or-later

//! A scratch reading, never merged: how often the table floor's guard and the last ply's terminal
//! check fire, per million nodes, on the bench and on positions from played games.

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;

use crate::bench::{DEPTH, HASH_MB, positions};
use crate::position::{Position, shipped_net};
use crate::search::{Limits, Search, search_thread};
use crate::syzygy::Tables;
use crate::tt::Table;

#[derive(Default, Clone, Copy)]
struct Tally {
    searches: u64,
    nodes: u64,
    probes: u64,
    floor_present: u64,
    floor_raised: u64,
    floor_withheld: u64,
    last_ply: u64,
    mates: u64,
    stalemates: u64,
    fifty: u64,
}

impl Tally {
    fn add(&mut self, s: &Search<'_>, probes: u64) {
        self.searches += 1;
        self.nodes += s.nodes();
        self.probes += probes;
        self.floor_present += s.diag_tb_floor_present();
        self.floor_raised += s.diag_tb_floor_raised();
        self.floor_withheld += s.diag_tb_floor_withheld();
        self.last_ply += s.diag_last_ply_visits();
        self.mates += s.diag_last_ply_mates();
        self.stalemates += s.diag_last_ply_stalemates();
        self.fifty += s.diag_last_ply_fifty();
    }

    #[allow(clippy::cast_precision_loss)]
    fn print(&self, label: &str) {
        let per = |n: u64| n as f64 * 1_000_000.0 / (self.nodes.max(1) as f64);
        println!(
            "DIAG {label}: searches {}, nodes {}, table probes {} ({:.1}/M), floor present {} ({:.3}/M), floor raised alpha {} ({:.3}/M), FLOOR WITHHELD {} ({:.4}/M), LAST PLY {} ({:.4}/M), mates {}, stalemates {}, fifty {} (terminal {:.4}/M)",
            self.searches,
            self.nodes,
            self.probes,
            per(self.probes),
            self.floor_present,
            per(self.floor_present),
            self.floor_raised,
            per(self.floor_raised),
            self.floor_withheld,
            per(self.floor_withheld),
            self.last_ply,
            per(self.last_ply),
            self.mates,
            self.stalemates,
            self.fifty,
            per(self.mates + self.stalemates + self.fifty),
        );
    }
}

fn on_stack<F: FnOnce() + Send + 'static>(work: F) {
    let t = search_thread().spawn(work).expect("a search thread");
    t.join().expect("the diag thread");
}

/// As `cadence bench` searches, with or without the tables.
fn bench_tally(tables: Option<&Tables>) -> Tally {
    let net = shipped_net().expect("the shipped net");
    let stop = AtomicBool::new(false);
    let tt = Table::new(HASH_MB).expect("a table");
    let mut tally = Tally::default();
    for fen in positions() {
        tt.clear();
        let board = Board::from_fen(fen).expect("a bench position");
        let mut pos = Position::scored_by(board, net.clone());
        let mut search = Search::new(&stop, &tt);
        search.set_limits(Limits::depth(DEPTH));
        let before = tables.map_or(0, Tables::hits);
        if let Some(t) = tables {
            search.set_tables(t, false);
        }
        search.run(&mut pos, &mut std::io::sink());
        tally.add(&search, tables.map_or(0, Tables::hits) - before);
    }
    tally
}

fn load_tables() -> Option<Tables> {
    let dir = std::env::var("CADENCE_SYZYGY_PATH").ok()?;
    let (tables, problems) = Tables::load(&dir, 7);
    assert!(problems.is_empty(), "{dir}: {problems:?}");
    assert_eq!(tables.cardinality(), 5, "a full five-man set");
    Some(tables)
}

#[test]
fn diag_530_bench() {
    on_stack(|| {
        let plain = bench_tally(None);
        plain.print("bench as shipped (no tables)");
        assert_eq!(plain.nodes, 7_498_944, "the bench count");
        if let Some(tables) = load_tables() {
            bench_tally(Some(&tables)).print("bench positions with the five-man tables");
        }
    });
}

#[test]
fn diag_530_games() {
    let Ok(file) = std::env::var("CADENCE_DIAG_FENS") else {
        println!("DIAG no game positions given");
        return;
    };
    let nodes: u64 = std::env::var("CADENCE_DIAG_NODES").map_or(200_000, |v| v.parse().unwrap());
    on_stack(move || {
        let tables = load_tables().expect("CADENCE_SYZYGY_PATH");
        let net = shipped_net().expect("the shipped net");
        let fens = std::fs::read_to_string(&file).expect("the positions");
        let stop = AtomicBool::new(false);
        let tt = Table::new(HASH_MB).expect("a table");
        let bands: [(u32, u32, &str); 4] = [
            (6, 7, "6 to 7 men"),
            (8, 12, "8 to 12 men"),
            (13, 20, "13 to 20 men"),
            (21, 32, "21 to 32 men"),
        ];
        let mut by_band = [Tally::default(); 4];
        let mut all = Tally::default();
        let mut skipped = 0;
        for fen in fens.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let board = Board::from_fen(fen).expect("a game position");
            // A root the tables cover is ranked by them, as the engine's own root does.
            if tables.covers(&board) {
                skipped += 1;
                continue;
            }
            let men = board.occupied().count();
            tt.clear();
            let mut pos = Position::scored_by(board, net.clone());
            let mut search = Search::new(&stop, &tt);
            search.set_limits(Limits {
                nodes: Some(nodes),
                ..Limits::default()
            });
            search.set_tables(&tables, false);
            let before = tables.hits();
            search.run(&mut pos, &mut std::io::sink());
            let probes = tables.hits() - before;
            all.add(&search, probes);
            for (i, (lo, hi, _)) in bands.iter().enumerate() {
                if (*lo..=*hi).contains(&men) {
                    by_band[i].add(&search, probes);
                }
            }
        }
        println!("DIAG game positions at {nodes} nodes each, {skipped} roots in the tables skipped");
        all.print("game positions, all");
        for (i, (_, _, label)) in bands.iter().enumerate() {
            by_band[i].print(&format!("game positions, {label}"));
        }
    });
}
