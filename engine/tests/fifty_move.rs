// SPDX-License-Identifier: GPL-3.0-or-later

//! The fifty-move rule at its boundary, and the table's guard against a stored result that rests on
//! it. The key does not carry the clock, so both are asked of cold and warmed tables.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_engine::score::{DRAW, INFINITE, Score, mate_in, mated_in};
use cadence_engine::search::Limits;
use cadence_engine::tt::Table;
use support::{position, table};

/// One node at ply one with the window given, on the table given.
fn ask(tt: &Table, fen: &str, depth: u32, alpha: Score, beta: Score) -> Score {
    let stop = AtomicBool::new(false);
    let mut search = support::search(Limits::depth(depth.max(1)), &stop, tt);
    search.node_window(&mut position(fen), depth, 1, alpha, beta)
}

/// The same placement at a zero clock.
fn at_zero(fen: &str) -> String {
    let mut fields: Vec<&str> = fen.split(' ').collect();
    fields[4] = "0";
    fields.join(" ")
}

/// Each position's value is the game's: mate on the hundredth half-move is mate, any other position
/// there is drawn, and at the ninety-ninth a move that neither mates nor resets the count draws.
/// Asked at depths 0 to 3, open and null windows about the draw, cold and warmed at clock 0.
#[test]
fn the_fifty_move_boundary_scores_each_position_as_the_game_does() {
    // The value at ply one, exact or a lower bound, and the shallowest depth that sees it.
    let cases: [(&str, &str, Score, bool, u32); 8] = [
        (
            "mated at 100",
            "7k/6Q1/6K1/8/8/8/8/8 b - - 100 60",
            mated_in(1),
            true,
            0,
        ),
        (
            "stalemate at 100",
            "7k/5Q2/6K1/8/8/8/8/8 b - - 100 60",
            DRAW,
            true,
            0,
        ),
        (
            "a queen up at 100",
            "7k/8/8/8/8/3Q4/8/K7 w - - 100 60",
            DRAW,
            true,
            0,
        ),
        (
            "mate in one at 99",
            "7k/8/6K1/8/8/8/Q7/8 w - - 99 60",
            mate_in(2),
            true,
            1,
        ),
        (
            "a queen up at 99",
            "7k/8/8/8/8/3Q4/8/K7 w - - 99 60",
            DRAW,
            true,
            0,
        ),
        (
            "a queen down at 99",
            "7k/8/8/8/8/3Q4/8/K7 b - - 99 60",
            DRAW,
            true,
            0,
        ),
        (
            "a queen down at 99 with a good capture first",
            "4r2k/Q7/8/4N3/8/8/8/K7 b - - 99 60",
            DRAW,
            true,
            0,
        ),
        (
            "a queen and a pawn move up at 99",
            "7k/8/8/8/8/3Q4/P7/K7 w - - 99 60",
            DRAW + 1,
            false,
            0,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, fen, value, exact, shallowest) in cases {
        for warm in [false, true] {
            for depth in shallowest..=3 {
                let fresh = || {
                    let tt = table();
                    if warm {
                        let _ = ask(&tt, &at_zero(fen), 4, -INFINITE, INFINITE);
                    }
                    tt
                };
                if exact {
                    let open = ask(&fresh(), fen, depth, -INFINITE, INFINITE);
                    if open != value {
                        wrong.push(format!("{name}, depth {depth}, warm {warm}: open {open}"));
                    }
                }
                for alpha in [DRAW - 1, DRAW] {
                    let got = ask(&fresh(), fen, depth, alpha, alpha + 1);
                    if (value > alpha) != (got > alpha) {
                        wrong.push(format!(
                            "{name}, depth {depth}, warm {warm}: ({alpha}, {}) returned {got}",
                            alpha + 1
                        ));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The highest half-move count any node of a traced search stood at, by replaying each recorded
/// call's line from the node searched.
#[cfg(debug_assertions)]
fn highest_clock(fen: &str, calls: &[cadence_engine::search::Call], root_ply: usize) -> u8 {
    let mut b = support::board(fen);
    let mut line: Vec<cadence_core::Move> = Vec::new();
    let mut highest = 0;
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
        highest = highest.max(b.halfmove_clock());
    }
    highest
}

/// A node whose table entry keeps its full depth must have searched no line to the hundredth
/// half-move, or a later visit at a lower clock reads a draw that is not there. Checks extend a
/// line past its depth, so the queen and the two rooks are asked at clocks up to the guard's edge.
#[cfg(debug_assertions)]
#[test]
fn a_node_stored_at_its_full_depth_searched_no_line_to_the_hundredth_half_move() {
    const DEPTH: u32 = 8;
    let mut wrong = Vec::new();
    for placement in [
        "7k/8/8/8/8/3Q4/8/K7 w",
        "7k/8/8/8/8/8/R7/1R4K1 w",
        support::MIDDLEGAME
            .split(" - ")
            .next()
            .expect("a placement"),
    ] {
        for clock in [70, 76, 82, 85, 88, 91] {
            let fen = format!("{placement} - - {clock} 60");
            let stop = AtomicBool::new(false);
            let tt = table();
            let mut search = support::search(Limits::depth(DEPTH), &stop, &tt);
            search.trace_calls();
            let _ = search.node_window(&mut position(&fen), DEPTH, 1, -INFINITE, INFINITE);
            let root = support::board(&fen);
            let stored = tt.probe(root.key()).expect("the node stored its entry");
            let highest = highest_clock(&fen, search.calls(), 1);
            if u32::from(stored.depth) == DEPTH && highest >= 100 {
                wrong.push(format!(
                    "{fen}: stored at depth {DEPTH}, a line reached half-move {highest}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
