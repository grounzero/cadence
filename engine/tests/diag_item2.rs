// SPDX-License-Identifier: GPL-3.0-or-later

//! A one-off reading of the depths the history gates and the null move's factor need.

mod support;

use std::fmt::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;

use cadence_core::generate_legal;
use cadence_engine::conthist;
use cadence_engine::search::Limits;
use cadence_engine::tune::{PARAMS, Tunable};
use cadence_nnue::{Network, Provenance};
use support::{Engine, MIDDLEGAME, board, table};

#[test]
fn diag_history_by_depth() {
    let mut report = String::new();
    let fen = support::standard_fen("kiwipete");
    for depth in [6u32, 7, 8, 9] {
        let stop = AtomicBool::new(false);
        let tt = table();
        let mut b = support::position(&fen);
        let mut s = support::search(Limits::depth(depth), &stop, &tt);
        let started = std::time::Instant::now();
        s.run(&mut b, &mut Vec::new());
        let us = b.side_to_move();
        let written = s.history().side(us).iter().filter(|&&v| v != 0).count();
        let scores: Vec<i32> = generate_legal(&b)
            .iter()
            .filter(|m| !m.is_noisy())
            .map(|m| s.history().get(us, m))
            .collect();
        writeln!(
            report,
            "DIAG history kiwipete depth {depth}: written {written}, root quiets max {:?} min {:?}, nodes {}, {:?}",
            scores.iter().max(),
            scores.iter().min(),
            s.nodes(),
            started.elapsed()
        ).expect("a line");
    }
    panic!("DIAG REPORT\n{report}");
}

#[test]
fn diag_conthist_by_depth() {
    let mut report = String::new();
    for depth in [6u32, 7, 8, 9] {
        let stop = AtomicBool::new(false);
        let tt = table();
        let mut p = support::position(MIDDLEGAME);
        let mut s = support::search(Limits::depth(depth), &stop, &tt);
        s.run(&mut p, &mut Vec::new());
        let pv = s.pv().to_vec();
        if pv.len() < 2 {
            writeln!(
                report,
                "DIAG conthist middlegame depth {depth}: a pv of {}",
                pv.len()
            )
            .expect("a line");
            continue;
        }
        for offset in [1usize, 2] {
            let mut b = board(MIDDLEGAME);
            let context = conthist::frame(&b, pv[0]).expect("a frame");
            b.make_move(pv[0]);
            if offset == 2 {
                b.make_move(pv[1]);
            }
            let row = s.continuation().row(context);
            let scores: Vec<i16> = generate_legal(&b)
                .iter()
                .filter(|m| !m.is_noisy())
                .map(|m| row[conthist::piece_to(&b, m)])
                .collect();
            writeln!(
                report,
                "DIAG conthist middlegame depth {depth} offset {offset}: max {:?} min {:?}",
                scores.iter().max(),
                scores.iter().min()
            )
            .expect("a line");
        }
    }
    panic!("DIAG REPORT\n{report}");
}

fn net_options() -> [String; 2] {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    let path = PATH.get_or_init(|| {
        let path =
            std::env::temp_dir().join(format!("cadence-diag-net-{}.cdnn", std::process::id()));
        let bytes = Network::seeded(7, Provenance::SelfPlay).to_bytes();
        std::fs::write(&path, bytes).expect("write the net file");
        path
    });
    [
        format!("setoption name EvalFile value {}", path.display()),
        "setoption name Use NNUE value true".to_string(),
    ]
}

fn net_nodes_at(setup: &[&str], depth: u32) -> u64 {
    let net = net_options();
    let position = format!("position fen {MIDDLEGAME}");
    let mut lines: Vec<&str> = net.iter().map(String::as_str).collect();
    lines.extend_from_slice(setup);
    lines.push(&position);
    let out = Engine::go(&lines, &format!("go depth {depth}"));
    let prefix = format!("info depth {depth} ");
    let line = out
        .iter()
        .rfind(|l| l.starts_with(&prefix))
        .expect("an iteration line");
    let toks: Vec<&str> = line.split_whitespace().collect();
    let at = toks.iter().position(|t| *t == "nodes").expect("nodes");
    toks[at + 1].parse().expect("a node count")
}

#[test]
fn diag_null_depth_factor_by_depth() {
    let mut report = String::new();
    let p = &PARAMS[Tunable::NullDepthFactor as usize];
    for depth in [6u32, 7, 8] {
        let untouched = net_nodes_at(&[], depth);
        let low = format!("setoption name {} value {}", p.name, p.spell(p.min));
        let high = format!("setoption name {} value {}", p.name, p.spell(p.max));
        let (low, high) = (net_nodes_at(&[&low], depth), net_nodes_at(&[&high], depth));
        writeln!(
            report,
            "DIAG null_depth_factor depth {depth}: untouched {untouched}, min {low}, max {high}"
        )
        .expect("a line");
    }
    panic!("DIAG REPORT\n{report}");
}

#[test]
fn diag_every_option_at_seven() {
    let mut report = String::new();
    let depth = 7;
    let untouched = net_nodes_at(&[], depth);
    for p in PARAMS {
        let moved: Vec<bool> = [p.min, p.max]
            .iter()
            .map(|&end| {
                let set = format!("setoption name {} value {}", p.name, p.spell(end));
                net_nodes_at(&[&set], depth) != untouched
            })
            .collect();
        writeln!(report, "DIAG option at {depth}: {} {moved:?}", p.name).expect("a line");
    }
    panic!("DIAG REPORT\n{report}");
}
