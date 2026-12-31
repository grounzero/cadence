// SPDX-License-Identifier: GPL-3.0-or-later

#![cfg(debug_assertions)]

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::{generate_legal, parse_uci};
use cadence_engine::position::Position;
use cadence_engine::score::{DRAW, INFINITE};
use cadence_engine::search::Limits;
use cadence_engine::transposition_table::Bound;
use support::{MIDDLEGAME, table};

const FAR_BELOW_THE_EVALUATION: i16 = -1_000;

fn after(fen: &str, line: &[&str]) -> Position {
    let mut node = support::netted(fen);
    for uci in line {
        let m = parse_uci(&generate_legal(&node), uci).expect("a legal move");
        node.make_move(m);
    }
    node
}

fn assert_searched_without(stored: &str, mut node: Position) {
    let left_out = parse_uci(&generate_legal(&node), stored).expect("a legal move");
    let stop = AtomicBool::new(false);
    let tt = table();
    tt.store(
        node.key(),
        left_out,
        FAR_BELOW_THE_EVALUATION,
        7,
        Bound::Lower,
    );
    let mut search = support::search(Limits::depth(8), &stop, &tt);
    search.trace_calls();
    let _ = search.node_window(&mut node, 8, 1, DRAW, INFINITE);
    let mut calls = search.calls().iter().skip_while(|c| c.verifying == 0);
    let question = calls.next().expect("the question was not asked");
    assert_eq!((question.ply, question.verifying), (1, 1));
    let next = calls.next().expect("a call after the question");
    assert_eq!((next.ply, next.verifying), (2, 1), "no move was searched");
    assert!(!next.moved.is_null(), "a null move was tried");
    assert_ne!(next.moved, left_out);
}

#[test]
fn no_margin_answers_with_a_move_left_out() {
    assert_searched_without("h7h6", after(MIDDLEGAME, &["h2h3"]));
}

#[test]
fn no_repetition_answers_with_a_move_left_out() {
    let start = "7k/8/8/8/8/3Q4/8/K7 w - - 0 60";
    let node = after(start, &["a1a2", "h8g8", "a2a1"]);
    assert!(node.has_upcoming_repetition());
    assert_searched_without("g8h8", node);
}
