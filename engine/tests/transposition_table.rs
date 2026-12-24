// SPDX-License-Identifier: GPL-3.0-or-later

//! A table has no oracle: every wrong version plays legal chess. The load-bearing gates are that a
//! torn read fails validation, that a repeated search is cheaper on a warm table, and that `bench`
//! clears between positions.

mod support;

#[path = "transposition_table/slot.rs"]
mod slot;

#[path = "transposition_table/sizing.rs"]
mod sizing;

#[path = "transposition_table/replacement.rs"]
mod replacement;

#[path = "transposition_table/search.rs"]
mod search;

#[path = "transposition_table/bench_seam.rs"]
mod bench_seam;

use std::sync::atomic::AtomicBool;

use cadence_core::Move;
use cadence_core::position::Board;
use cadence_engine::position::Position;
use cadence_engine::score::Score;
use cadence_engine::search::Limits;
use cadence_engine::transposition_table::Table;
use cadence_nnue::AnyNetwork;
use cadence_nnue::net::EMBEDDED;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn search_with(board: &mut Position, depth: u32, tt: &Table) -> (Move, Score, u64) {
    let stop = AtomicBool::new(false);
    let mut sink = Vec::new();
    let mut s = support::search(Limits::depth(depth), &stop, tt);
    let best = s.run(board, &mut sink);
    (best, s.reported_score(), s.nodes())
}

/// The position as the bench builds it, scored by the net the build ships where it ships one.
fn bench_position(fen: &str) -> Position {
    let board = Board::from_fen(fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
    match AnyNetwork::shipped(EMBEDDED) {
        Some(net) => Position::with_net(board, net.expect("the shipped net loads")),
        None => Position::new(board),
    }
}

fn table(mb: usize) -> Table {
    Table::new(mb).unwrap_or_else(|| panic!("a {mb} MB table"))
}

/// The search with no table at all, the baseline for what the table changes.
fn no_table() -> Table {
    Table::with_buckets(0).expect("a table of no buckets")
}

// ---------------------------------------------------------------------------
// Replacement and aging
// ---------------------------------------------------------------------------

/// Everything lands in the same four slots, which makes the replacement scheme observable.
fn one_bucket() -> Table {
    Table::with_buckets(1).expect("a one-bucket table")
}
