// SPDX-License-Identifier: GPL-3.0-or-later

//! Pondering is thinking in the opponent's time about an expected move, and a `ponderhit` says that
//! the move was played and the clock now runs. This test has a binary of its own because cargo runs
//! test binaries one at a time, so no other test's search competes for the cores while it is timed.

mod support;

use std::sync::atomic::{AtomicBool, Ordering};

use cadence_core::position::Board;
use cadence_core::{Colour, START_FEN};
use cadence_engine::position::Position;
use cadence_engine::search::{Limits, PonderHit};
use cadence_engine::time::budget;
use cadence_engine::transposition_table::Table;

fn limits(s: &str) -> Limits {
    Limits::parse(s.split_whitespace())
}

/// The `ponderhit` is given before the search starts, so the whole search runs on the clock and
/// must end by itself, without `stop`.
#[test]
fn a_ponder_that_is_hit_becomes_a_clocked_search() {
    // The clock is read only every 1024 nodes, so a test machine that stalls between two reads
    // finishes late by the length of the stall. A stall of 9 ms was measured on one.
    const STALL_MS: u64 = 100;

    let stop = AtomicBool::new(false);
    let hit = PonderHit::new();
    hit.hit();
    let tt = Table::new(16).expect("a table");
    let mut board = Position::new(Board::from_fen(START_FEN).expect("the start position"));
    let mut s = support::search(limits("ponder wtime 20000 btime 20000"), &stop, &tt);
    s.set_ponder_hit(&hit);
    let best = s.run(&mut board, &mut Vec::new());

    assert!(!best.is_null(), "no move from a hit ponder");
    assert!(
        !stop.load(Ordering::Relaxed),
        "the test raised stop, so this measured nothing"
    );
    assert!(
        !s.iterations_ms().is_empty(),
        "a hit ponder recorded no iteration, so it never took the clock"
    );
    let budget = budget(&limits("wtime 20000 btime 20000"), Colour::White).expect("a budget");
    assert!(
        s.iterations_ms()
            .last()
            .is_some_and(|&ms| ms <= budget.hard + STALL_MS),
        "the ladder ran past the hard budget it took on the hit: {:?}",
        s.iterations_ms()
    );
}
