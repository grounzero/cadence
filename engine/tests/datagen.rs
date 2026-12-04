// SPDX-License-Identifier: GPL-3.0-or-later

//! A game ends by the rules alone, a game is a function of its seed and number, a run's file is the
//! same at any thread count, a record replays to the ending it names, and extraction splits by game
//! and keeps no position in check. A game's searches share one set of histories, empty at its start.

mod support;

#[path = "datagen/games.rs"]
mod games;

#[path = "datagen/extraction.rs"]
mod extraction;

#[path = "datagen/command.rs"]
mod command;

use cadence_engine::datagen::record::Record;
use cadence_engine::datagen::{self, extract};
use cadence_engine::tt::Table;
use cadence_engine::version::VERSION;

fn table() -> Table {
    Table::new(datagen::HASH_MB).expect("a datagen table")
}

fn run(seed: u64, games: u64, threads: usize) -> Vec<u8> {
    let mut out = Vec::new();
    datagen::generate(seed, games, threads, &mut out, &mut |_| {}).expect("a run into memory");
    out
}

/// A run header for records built by hand rather than played.
fn handmade(games: u64) -> String {
    datagen::provenance(0, games).replacen(VERSION, "0.0.0-handmade", 1)
}

fn listed(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("lists")
        .map(|e| {
            e.expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

fn records(file: &[u8]) -> Vec<Record> {
    std::str::from_utf8(file)
        .expect("utf-8")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| Record::parse(l).unwrap_or_else(|e| panic!("{l}: {e}")))
        .collect()
}

// Extraction
// ---------------------------------------------------------------------------

fn extract(file: &[u8], every: u64) -> (String, String, extract::Stats) {
    let (mut train, mut holdout) = (Vec::new(), Vec::new());
    let stats = extract::extract(file, &mut train, &mut holdout, every).expect("extracts");
    let s = |v: Vec<u8>| String::from_utf8(v).expect("utf-8");
    (s(train), s(holdout), stats)
}

fn positions(text: &str) -> Vec<&str> {
    text.lines().filter(|l| !l.starts_with('#')).collect()
}

// Extraction's paths
// ---------------------------------------------------------------------------

/// A fresh directory holding `games.txt`, a short run, and the run's bytes.
fn scratch(name: &str) -> (support::Scratch, Vec<u8>) {
    let dir = support::Scratch::new(name);
    let games = run(9, 3, 1);
    std::fs::write(dir.join("games.txt"), &games).expect("writes");
    (dir, games)
}

fn names(left: &[(String, Vec<u8>)]) -> Vec<&str> {
    left.iter().map(|(entry, _)| entry.as_str()).collect()
}
