// SPDX-License-Identifier: GPL-3.0-or-later

//! The allocation is tested as arithmetic over a grid, then never losing on time as a property of
//! it, then against the binary. The games on a clock the test keeps are in a binary of their own.

mod support;

#[path = "time/budget.rs"]
mod budget;

#[path = "time/binary.rs"]
mod binary;

#[path = "time/unfinished.rs"]
mod unfinished;

#[path = "time/kept_root.rs"]
mod kept_root;

#[path = "time/soft_budget.rs"]
mod soft_budget;

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use cadence_core::position::Board;
use cadence_core::{Colour, Move};
use cadence_engine::position::Position;
use cadence_engine::search::{Limits, Search};
use cadence_engine::time::{Budget, budget};
use cadence_engine::transposition_table::Table;
use support::HEDGEHOG;

fn limits(s: &str) -> Limits {
    Limits::parse(s.split_whitespace())
}

fn clock(time: u64, inc: u64, movestogo: Option<u32>) -> Budget {
    let mut l = limits(&format!("wtime {time} btime {time} winc {inc} binc {inc}"));
    l.movestogo = movestogo;
    budget(&l, Colour::White).expect("a clock gives a budget")
}

const TIMES: [u64; 9] = [1, 20, 21, 50, 100, 500, 1000, 8000, 3_600_000];

const INCS: [u64; 5] = [0, 10, 80, 400, 1000];

const MTG: [Option<u32>; 5] = [None, Some(1), Some(5), Some(20), Some(40)];

/// So the ladder is the shape the engine searches, not one a starved table produces.
const HASH_MB: usize = 16;

/// In process, so no part of the measurement is a binary starting up.
fn ladder(limits: Limits) -> (Vec<u64>, u64) {
    let stop = AtomicBool::new(false);
    let tt = Table::new(HASH_MB).expect("a table");
    let mut board = Position::new(Board::from_fen(HEDGEHOG).expect("the middlegame position"));
    let mut s = support::search(limits, &stop, &tt);
    let start = Instant::now();
    s.run(&mut board, &mut std::io::sink());
    let returned = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    (s.iterations_ms().to_vec(), returned)
}

// ---------------------------------------------------------------------------
// The root move and score kept across iterations
// ---------------------------------------------------------------------------

// Kept once per completed iteration and read back as the run it is; no rule reading it is asserted
// here.

/// In process and with its own table, for `ladder`'s reason.
fn searched<T>(fen: &str, limits: Limits, read: impl FnOnce(&Search, Move) -> T) -> T {
    let stop = AtomicBool::new(false);
    let tt = Table::new(HASH_MB).expect("a table");
    let mut board = Position::new(Board::from_fen(fen).expect("a position"));
    let mut s = support::search(limits, &stop, &tt);
    let best = s.run(&mut board, &mut std::io::sink());
    read(&s, best)
}

/// Stated as the two halves of the property, not by recomputing the count, which would only show
/// two copies of one loop agree.
fn assert_the_run_is_the_trailing_one(s: &Search) {
    let roots = s.iteration_roots();
    let run = s.stable_iterations();
    let Some(&(last, _)) = roots.last() else {
        assert_eq!(run, 0, "no iteration completed and the run is {run}");
        return;
    };
    assert!(
        (1..=roots.len()).contains(&run),
        "run {run} over {} entries: {roots:?}",
        roots.len()
    );
    assert!(
        roots[roots.len() - run..].iter().all(|&(m, _)| m == last),
        "the run covers a move that is not the last: {roots:?}"
    );
    assert!(
        run == roots.len() || roots[roots.len() - run - 1].0 != last,
        "the run stops short of an equal move: {roots:?}"
    );
}

// ---------------------------------------------------------------------------
// The soft budget scaled by the run of iterations on one move
// ---------------------------------------------------------------------------

fn clocked(time: u64, inc: u64, movestogo: Option<u32>) -> Limits {
    let mut l = limits(&format!("wtime {time} btime {time} winc {inc} binc {inc}"));
    l.movestogo = movestogo;
    l
}

/// Sudden death at `time` a side, the lag measured as `lag` and the game at `move_number`.
fn sudden_death(time: u64, lag: Option<u64>, move_number: u32) -> Budget {
    let mut l = limits(&format!("wtime {time} btime {time}"));
    l.lag = lag;
    l.move_number = Some(move_number);
    budget(&l, Colour::White).expect("a clock gives a budget")
}
