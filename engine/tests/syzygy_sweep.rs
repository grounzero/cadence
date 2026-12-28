// SPDX-License-Identifier: GPL-3.0-or-later

//! A node on the principal variation must have an open window, and any other node one a point wide.
//! Real searches with every five-piece table check that here, so the test needs the full set in
//! `CADENCE_SYZYGY_PATH`.

mod support;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use cadence_core::generate_legal;
use cadence_core::position::Board;
use cadence_engine::search::Limits;
use cadence_engine::syzygy::Tables;
use support::{Rng, position, table};

/// Six pieces with the kings, so no table covers the root and a capture leads into the five-piece
/// tables.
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

/// Deep enough to meet the fault: over three hundred positions, twenty searches reached the
/// mismatch when a table's floor could narrow an open window to one point.
const DEPTH: u32 = 9;
const POSITIONS: usize = 300;

/// Square 0 is a1.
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

static CAUGHT: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// A debug build panics where a node's kind and window disagree, so each search runs with its
/// panics caught. Any other panic is a failure too.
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
