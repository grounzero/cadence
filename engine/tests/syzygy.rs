// SPDX-License-Identifier: GPL-3.0-or-later

//! Syzygy tablebases hold solved endings: a WDL file the outcome (win, draw or loss), and a DTZ
//! file the distance in plies to the next capture or pawn move. The ignored tests read the files
//! `tests/fixtures/syzygy.sha256` names from the directory in `CADENCE_SYZYGY_PATH`.

mod support;

#[path = "syzygy/tables.rs"]
mod tables;

#[path = "syzygy/root.rs"]
mod root;

#[path = "syzygy/rank.rs"]
mod rank;

#[path = "syzygy/band.rs"]
mod band;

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

/// A directory of its own, so that a test can leave a table out or damage one.
fn scratch(name: &str, files: &[&str]) -> support::Scratch {
    let dir = support::Scratch::new(&format!("syzygy-{name}"));
    for file in files {
        std::fs::copy(PathBuf::from(fixtures()).join(file), dir.join(file)).unwrap();
    }
    dir
}

/// Outcomes only: no DTZ file is there to give a distance.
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

/// Only the tables of three and four pieces.
fn fixture_files() -> Vec<&'static str> {
    include_str!("../../tests/fixtures/syzygy.sha256")
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        // A name such as `KRvKB` is one letter for each piece and a `v`, so five characters are at
        // most four pieces.
        .filter(|f| f.find('.').is_some_and(|dot| dot <= 5))
        .collect()
}

/// A test that counts what loads must not see a larger set installed in the same directory.
fn fixture_set(name: &str) -> support::Scratch {
    scratch(name, &fixture_files())
}

fn scores(dir: &Path, fen: &str, depth: u32) -> (Vec<String>, String) {
    scores_after(dir, &[], fen, &format!("go depth {depth}"))
}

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

fn spelled(moves: &[Move]) -> Vec<String> {
    let mut out: Vec<String> = moves.iter().map(|m| m.to_uci_chess960()).collect();
    out.sort();
    out
}
