// SPDX-License-Identifier: GPL-3.0-or-later

//! The UCI loop is tested by running the binary, because nothing that links the engine as a library
//! goes through it. Its handlers are tested as functions in `position_handler.rs` and
//! `bestmove.rs`.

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

/// Found by name, as a GUI finds it, so that a field can be added without moving the others.
fn field<T: std::str::FromStr>(line: &str, name: &str) -> Option<T> {
    let toks: Vec<&str> = line.split_whitespace().collect();
    let at = toks.iter().position(|t| *t == name)?;
    toks.get(at + 1)?.parse().ok()
}

/// `nps` and `time` depend on the machine and not on the tree, so they are taken out before two
/// searches are compared.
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
