// SPDX-License-Identifier: GPL-3.0-or-later

//! The ignored tests read the tables `tests/fixtures/syzygy.sha256` names from the directory
//! `CADENCE_SYZYGY_PATH` gives, which CI fetches by checksum. The rest need no table.

mod support;

#[path = "syzygy/tables.rs"]
mod tables;

#[path = "syzygy/root.rs"]
mod root;

#[path = "syzygy/rank.rs"]
mod rank;

#[path = "syzygy/band.rs"]
mod band;

#[path = "syzygy/defects.rs"]
mod defects;

use std::path::{Path, PathBuf};

use cadence_core::Move;
use cadence_engine::syzygy::Tables;
use support::Engine;

fn fixtures() -> String {
    std::env::var("CADENCE_SYZYGY_PATH").expect("CADENCE_SYZYGY_PATH names the fixtures")
}

fn loaded(dir: &str) -> Tables {
    let (tables, problems) = Tables::load(dir, 7);
    assert!(problems.is_empty(), "{dir}: {problems:?}");
    tables
}

/// A fresh directory holding the named fixtures, so a gate can leave a table out or spoil one.
fn scratch(name: &str, files: &[&str]) -> support::Scratch {
    let dir = support::Scratch::new(&format!("syzygy-{name}"));
    for file in files {
        std::fs::copy(PathBuf::from(fixtures()).join(file), dir.join(file)).unwrap();
    }
    dir
}

/// The fixture set's six WDL files and none of its distances.
fn wdl_only(name: &str) -> support::Scratch {
    scratch(
        name,
        &[
            "KBvK.rtbw",
            "KNvK.rtbw",
            "KPvK.rtbw",
            "KQvK.rtbw",
            "KRvK.rtbw",
            "KRvKB.rtbw",
        ],
    )
}

/// The three- and four-piece tables `tests/fixtures/syzygy.sha256` names.
fn fixture_files() -> Vec<&'static str> {
    include_str!("../../tests/fixtures/syzygy.sha256")
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        // A name's letters before the dot are its pieces and a `v`.
        .filter(|f| f.find('.').is_some_and(|dot| dot <= 5))
        .collect()
}

/// Only those tables, for a gate that counts what loads and so must not see a fuller set installed
/// beside them.
fn fixture_set(name: &str) -> support::Scratch {
    scratch(name, &fixture_files())
}

/// Every score the iterations print from `fen` at `depth`, with the tables in `dir`, and the move.
fn scores(dir: &Path, fen: &str, depth: u32) -> (Vec<String>, String) {
    scores_after(dir, &[], fen, &format!("go depth {depth}"))
}

/// The same after the options given, for the `go` line given.
fn scores_after(dir: &Path, options: &[&str], fen: &str, go: &str) -> (Vec<String>, String) {
    let mut e = Engine::spawn();
    e.send(&format!(
        "setoption name SyzygyPath value {}",
        dir.display()
    ));
    for option in options {
        e.send(option);
    }
    e.sync();
    e.send(&format!("position fen {fen}"));
    e.send(go);
    let lines = e.read_until("bestmove ");
    e.quit();
    let scores = lines
        .iter()
        .filter(|l| l.starts_with("info depth"))
        .map(|l| {
            let words: Vec<&str> = l.split_whitespace().collect();
            let at = words.iter().position(|&w| w == "score").expect("a score");
            format!("{} {}", words[at + 1], words[at + 2])
        })
        .collect();
    let best = lines.last().and_then(|l| l.split_whitespace().nth(1));
    (scores, best.unwrap_or_default().to_string())
}

fn line(moves: &[Move]) -> String {
    moves
        .iter()
        .map(|m| m.to_uci_chess960())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The moves as `bestmove` spells them, sorted.
fn spelled(moves: &[Move]) -> Vec<String> {
    let mut out: Vec<String> = moves.iter().map(|m| m.to_uci_chess960()).collect();
    out.sort();
    out
}
