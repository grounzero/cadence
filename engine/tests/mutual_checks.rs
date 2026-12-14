// SPDX-License-Identifier: GPL-3.0-or-later

//! A scratch reading, never merged: whether a run of checks by both sides carries a line from a
//! node past the plies the fifty-move guard allows it.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::Move;
use cadence_engine::score::INFINITE;
use cadence_engine::search::Limits;
use support::{position, table};

/// The highest half-move count any traced node stood at, and the line that reached it with a mark
/// on each move that gives check.
#[cfg(debug_assertions)]
fn highest(fen: &str, calls: &[cadence_engine::search::Call], root_ply: usize) -> (u8, String) {
    let mut b = support::board(fen);
    let mut line: Vec<Move> = Vec::new();
    let mut best = (0, String::new());
    for c in calls {
        let below = c.ply - root_ply;
        while line.len() >= below.max(1) {
            let Some(m) = line.pop() else { break };
            if m.is_null() {
                b.unmake_null_move();
            } else {
                b.unmake_move(m);
            }
        }
        if below > 0 {
            if c.moved.is_null() {
                b.make_null_move();
            } else {
                b.make_move(c.moved);
            }
            line.push(c.moved);
        }
        if b.halfmove_clock() > best.0 {
            let mut replay = support::board(fen);
            let mut text = Vec::new();
            for &m in &line {
                if m.is_null() {
                    replay.make_null_move();
                    text.push("null".to_string());
                } else {
                    let uci = m.to_uci_chess960();
                    replay.make_move(m);
                    text.push(format!("{uci}{}", if replay.in_check() { "+" } else { "" }));
                }
            }
            best = (b.halfmove_clock(), text.join(" "));
        }
    }
    best
}

#[cfg(debug_assertions)]
#[test]
fn mutual_checks_against_the_guard() {
    for depth in [6_u32, 8] {
        let bound = 2 * depth + 1;
        for placement in [
            "7k/8/8/8/8/3Q4/8/K7 w",
            "7k/8/8/8/8/8/R7/1R4K1 w",
            "8/8/3k4/8/8/2Q5/4q3/6K1 w",
            "3q3k/8/8/8/8/8/8/3Q3K w",
            "6k1/5q2/8/8/8/8/5Q2/6K1 w",
            "r5k1/5q2/8/8/8/8/5Q2/R5K1 w",
            "8/1k6/8/3q4/8/3Q4/6K1/8 w",
            "8/8/8/3k4/8/8/2R5/K6r w",
        ] {
            let edge = 99 - bound;
            for clock in [edge - 12, edge - 6, edge] {
                let fen = format!("{placement} - - {clock} 60");
                let stop = AtomicBool::new(false);
                let tt = table();
                let mut search = support::search(Limits::depth(depth), &stop, &tt);
                search.trace_calls();
                let _ = search.node_window(&mut position(&fen), depth, 1, -INFINITE, INFINITE);
                let root = support::board(&fen);
                let stored = tt.probe(root.key()).map_or(-1, |e| i64::from(e.depth));
                let (high, line) = highest(&fen, search.calls(), 1);
                let plies = u32::from(high) - clock;
                let flag = if plies > bound { "OVER" } else { "ok" };
                eprintln!(
                    "depth {depth} bound {bound} | {fen} | stored {stored} | highest {high}, \
                     {plies} plies {flag} | {line}"
                );
            }
        }
    }
}

/// A pawnless placement with both kings and each side's pieces on random empty squares, or `None`
/// where the side not to move would stand in check or the kings would touch.
fn random_placement(rng: &mut cadence_core::rng::Rng) -> Option<String> {
    const SETS: [&str; 6] = ["Q", "QR", "QB", "QN", "RB", "QQ"];
    let mut squares = [' '; 64];
    let mut put = |c: char, rng: &mut cadence_core::rng::Rng| loop {
        let s = rng.below(64);
        if squares[s] == ' ' {
            squares[s] = c;
            break s;
        }
    };
    let wk = put('K', rng);
    let bk = put('k', rng);
    let (wf, wr, bf, br) = (wk % 8, wk / 8, bk % 8, bk / 8);
    if wf.abs_diff(bf) <= 1 && wr.abs_diff(br) <= 1 {
        return None;
    }
    for c in SETS[rng.below(SETS.len())].chars() {
        put(c, rng);
    }
    for c in SETS[rng.below(SETS.len())].chars() {
        put(c.to_ascii_lowercase(), rng);
    }
    let mut rows = Vec::new();
    for rank in (0..8).rev() {
        let mut row = String::new();
        let mut empty = 0;
        for file in 0..8 {
            let c = squares[rank * 8 + file];
            if c == ' ' {
                empty += 1;
            } else {
                if empty > 0 {
                    row.push_str(&empty.to_string());
                    empty = 0;
                }
                row.push(c);
            }
        }
        if empty > 0 {
            row.push_str(&empty.to_string());
        }
        rows.push(row);
    }
    let placement = rows.join("/");
    let side = if rng.below(2) == 0 { "w" } else { "b" };
    let other = if side == "w" { "b" } else { "w" };
    let flipped = cadence_core::position::Board::from_fen(&format!("{placement} {other} - - 0 1")).ok()?;
    if flipped.in_check() {
        return None;
    }
    cadence_core::position::Board::from_fen(&format!("{placement} {side} - - 0 1")).ok()?;
    Some(format!("{placement} {side}"))
}

/// Random pawnless endings with queens, each at the clock where the guard still stores the node at
/// its full depth, so any line past the bound reaches the hundredth half-move.
#[cfg(debug_assertions)]
#[test]
fn a_sweep_of_random_endings_against_the_guard() {
    const DEPTH: u32 = 6;
    let bound = 2 * DEPTH + 1;
    let clock = 99 - bound;
    let mut rng = cadence_core::rng::Rng::new(20_261_214);
    let (mut read, mut over, mut worst) = (0, 0, Vec::new());
    while read < 2_000 {
        let Some(placement) = random_placement(&mut rng) else {
            continue;
        };
        read += 1;
        let fen = format!("{placement} - - {clock} 60");
        let stop = AtomicBool::new(false);
        let tt = table();
        let mut search = support::search(Limits::depth(DEPTH), &stop, &tt);
        search.trace_calls();
        let _ = search.node_window(&mut position(&fen), DEPTH, 1, -INFINITE, INFINITE);
        let stored = tt
            .probe(support::board(&fen).key())
            .map_or(-1, |e| i64::from(e.depth));
        let (high, line) = highest(&fen, search.calls(), 1);
        let plies = u32::from(high) - clock;
        if plies > bound {
            over += 1;
            worst.push((plies, stored, fen.clone(), line));
        }
    }
    worst.sort_by(|a, b| b.0.cmp(&a.0));
    eprintln!("sweep depth {DEPTH} bound {bound} clock {clock}: {read} positions, {over} over");
    for (plies, stored, fen, line) in worst.iter().take(12) {
        eprintln!("sweep over | {plies} plies | stored {stored} | {fen} | {line}");
    }
}
