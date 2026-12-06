// SPDX-License-Identifier: GPL-3.0-or-later

//! The UCI plumbing is tested as a subprocess or not at all: nothing linking the crate as a library
//! exercises it. The handlers are tested as functions in `position_handler.rs` and `bestmove.rs`.

mod support;

#[path = "uci/session.rs"]
mod session;

#[path = "uci/go.rs"]
mod go;

#[path = "uci/info.rs"]
mod info;

#[path = "uci/ponder.rs"]
mod ponder;

#[path = "uci/searchmoves.rs"]
mod searchmoves;

use cadence_core::position::Board;
use cadence_core::{generate_legal, parse_uci, to_uci};
use support::bestmove;

// ---------------------------------------------------------------------------
// go / stop / bestmove
// ---------------------------------------------------------------------------

/// Spelled the way `to_uci` spells it under `chess960`.
fn assert_bestmove_legal(out: &str, fen: &str, chess960: bool) {
    let mv = bestmove(out);
    let board = Board::from_fen(fen).expect("fen parses");
    let legal = generate_legal(&board);
    let m = parse_uci(&legal, &mv)
        .unwrap_or_else(|| panic!("bestmove {mv} is not legal in {fen}; output {out:?}"));
    assert_eq!(
        mv,
        to_uci(m, &legal, chess960),
        "bestmove spelled for the wrong UCI_Chess960 value (chess960={chess960})"
    );
}

// ---------------------------------------------------------------------------
// The info fields a watcher reads
// ---------------------------------------------------------------------------

/// By token position, as a GUI reads it, so a field can be inserted without moving the others.
fn field<T: std::str::FromStr>(line: &str, name: &str) -> Option<T> {
    let toks: Vec<&str> = line.split_whitespace().collect();
    let at = toks.iter().position(|t| *t == name)?;
    toks.get(at + 1)?.parse().ok()
}

/// Both are wall-clock readings of the run, not the tree.
fn iteration_lines(out: &[String]) -> Vec<String> {
    out.iter()
        .filter(|l| l.starts_with("info depth "))
        .map(|l| {
            let toks: Vec<&str> = l.split_whitespace().collect();
            let mut kept = Vec::new();
            let mut i = 0;
            while i < toks.len() {
                if toks[i] == "nps" || toks[i] == "time" {
                    i += 2;
                    continue;
                }
                kept.push(toks[i]);
                i += 1;
            }
            kept.join(" ")
        })
        .collect()
}
