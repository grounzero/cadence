// SPDX-License-Identifier: GPL-3.0-or-later

//! No outside source says what a table should answer, and an engine with a faulty one still plays
//! legal chess. So these tests look for what a fault would break: a half-written entry must be
//! refused, a repeated search must cost less, and the bench must clear the table between positions.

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

use cadence_core::position::Board;
use cadence_engine::position::Position;
use cadence_engine::transposition_table::Table;
use cadence_nnue::AnyNetwork;
use cadence_nnue::net::EMBEDDED;
use support::search_with;

/// As the bench builds it, scored by the net the build ships where it ships one.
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

/// A table of no buckets stores and finds nothing, so this is the search without a table.
fn no_table() -> Table {
    Table::with_buckets(0).expect("a table of no buckets")
}

/// Everything lands in the same four slots, so a test can see which one is replaced.
fn one_bucket() -> Table {
    Table::with_buckets(1).expect("a one-bucket table")
}
