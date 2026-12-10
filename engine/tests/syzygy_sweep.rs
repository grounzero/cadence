// SPDX-License-Identifier: GPL-3.0-or-later

//! Real searches with every five-man table, asked whether any node's window disagrees with the kind
//! it was searched as. It reads the full set `CADENCE_SYZYGY_PATH` names, which CI fetches nightly.

mod support;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use cadence_core::generate_legal;
use cadence_core::position::Board;
use cadence_engine::search::Limits;
use cadence_engine::syzygy::Tables;
use support::{Rng, position, table};

/// Six-man materials whose captures fall into five-man tables.
const MATERIALS: [(&str, &str); 8] = [
    ("RP", "rp"),
    ("RB", "rn"),
    ("QP", "qp"),
    ("RN", "rp"),
    ("BP", "np"),
    ("RR", "rb"),
    ("QP", "rp"),
    ("RP", "bp"),
];

/// Searched to this depth, where a seeded set of three hundred hit the mismatch twenty times before
/// the table floor kept the window open.
const DEPTH: u32 = 9;
const POSITIONS: usize = 300;

/// A placement as the board field of a FEN, from (square, piece) pairs, square 0 being a1.
fn placement(pieces: &[(usize, char)]) -> String {
    let mut ranks = Vec::new();
    for rank in (0..8).rev() {
        let mut row = String::new();
        let mut empty = 0;
        for file in 0..8 {
            match pieces.iter().find(|(s, _)| *s == rank * 8 + file) {
                Some((_, p)) => {
                    if empty > 0 {
                        row.push_str(&empty.to_string());
                        empty = 0;
                    }
                    row.push(*p);
                }
                None => empty += 1,
            }
        }
        if empty > 0 {
            row.push_str(&empty.to_string());
        }
        ranks.push(row);
    }
    ranks.join("/")
}

/// An empty square, on ranks two to seven for a pawn.
fn free(rng: &mut Rng, pieces: &[(usize, char)], pawn: bool) -> usize {
    loop {
        let s = if pawn {
            8 + rng.below(48)
        } else {
            rng.below(64)
        };
        if !pieces.iter().any(|(t, _)| *t == s) {
            return s;
        }
    }
}

/// The next legal position outside the tables, with the side to move chosen by the walk.
fn next_position(rng: &mut Rng, tables: &Tables) -> String {
    loop {
        let (white, black) = MATERIALS[rng.below(MATERIALS.len())];
        let mut pieces: Vec<(usize, char)> = Vec::new();
        for p in ['K', 'k']
            .into_iter()
            .chain(white.chars())
            .chain(black.chars())
        {
            let s = free(rng, &pieces, p.eq_ignore_ascii_case(&'p'));
            pieces.push((s, p));
        }
        let (wk, bk) = (pieces[0].0, pieces[1].0);
        if (wk % 8).abs_diff(bk % 8) <= 1 && (wk / 8).abs_diff(bk / 8) <= 1 {
            continue;
        }
        let (side, other) = if rng.below(2) == 0 {
            ('w', 'b')
        } else {
            ('b', 'w')
        };
        let field = placement(&pieces);
        if Board::from_fen(&format!("{field} {other} - - 0 40")).is_ok_and(|b| b.in_check()) {
            continue;
        }
        let fen = format!("{field} {side} - - 0 40");
        let Ok(b) = Board::from_fen(&fen) else {
            continue;
        };
        if !generate_legal(&b).is_empty() && !tables.covers(&b) {
            return fen;
        }
    }
}

/// What the panic hook caught, read after each search.
static CAUGHT: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// A debug build checks every call's kind against its window, so a mismatch is a panic the hook
/// catches; any other panic is counted beside it.
#[test]
#[ignore = "reads a full five-man set from CADENCE_SYZYGY_PATH"]
fn real_searches_never_give_a_pv_node_a_null_window() {
    let dir = std::env::var("CADENCE_SYZYGY_PATH").expect("CADENCE_SYZYGY_PATH names the tables");
    let (tables, problems) = Tables::load(&dir, 7);
    assert!(problems.is_empty(), "{dir}: {problems:?}");
    assert_eq!(tables.cardinality(), 5, "a full five-man set");
    std::panic::set_hook(Box::new(|info| {
        CAUGHT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(info.to_string());
    }));
    let mut rng = Rng::new(0x5eed_0f7a_b1e5);
    let mut failed = Vec::new();
    for _ in 0..POSITIONS {
        let fen = next_position(&mut rng, &tables);
        CAUGHT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        let stop = AtomicBool::new(false);
        let tt = table();
        let searched = catch_unwind(AssertUnwindSafe(|| {
            let mut search = support::search(Limits::depth(DEPTH), &stop, &tt);
            search.set_tables(&tables, false);
            search.run(&mut position(&fen), &mut Vec::<u8>::new());
        }));
        if searched.is_err() {
            let caught = CAUGHT
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .join(" | ");
            failed.push(format!("{fen}: {}", caught.replace('\n', " ")));
        }
    }
    let _ = std::panic::take_hook();
    assert!(
        failed.is_empty(),
        "{} of {POSITIONS} searches panicked: {failed:#?}",
        failed.len()
    );
}
