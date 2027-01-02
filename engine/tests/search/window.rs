// SPDX-License-Identifier: GPL-3.0-or-later

//! The window is the range between alpha and beta that a search is asked about. A score outside it
//! comes back as a bound and not as an exact value.

use std::sync::atomic::AtomicBool;

use cadence_core::{Move, generate_legal};
use cadence_engine::score::{self, Score, points};
use cadence_engine::search::Limits;
use cadence_engine::transposition_table::{Bound, Table};

use super::sample;
use crate::support;

/// Searched with no table, so the root's value depends on the position and the depth alone.
const WINDOW_DEPTH: u32 = 7;

/// The deepest depth, as measured, at which the pawn endgames still give one value whatever the
/// window. Past it, rules that read the window or a move's place in the list change the value.
const BRACKET_DEPTH: u32 = 2;

fn no_table() -> Table {
    Table::with_buckets(0).expect("a table of no buckets")
}

/// The value lies inside the window, so the search must return it exactly. Deeper than this,
/// pruning and move order depend on the window, and a table is left out because its stored scores
/// would too.
#[test]
fn a_window_that_brackets_the_value_returns_the_value() {
    let stop = AtomicBool::new(false);
    for (fen, depths) in sample().into_iter().map(|f| (f, 1..=1)).chain(
        support::PAWN_ENDGAMES
            .into_iter()
            .map(|f| (f.to_string(), 1..=BRACKET_DEPTH)),
    ) {
        let mut b = support::position(&fen);
        for depth in depths {
            let tt = no_table();
            let full = support::search(Limits::default(), &stop, &tt).node(&mut b, depth, 0);
            let open = support::search(Limits::default(), &stop, &tt).node_window(
                &mut b,
                depth,
                0,
                score::below(full),
                score::above(full),
            );
            assert_eq!(
                open,
                full,
                "{fen}: depth {depth}, the window ({}, {}) did not agree with the full one",
                score::below(full),
                score::above(full)
            );
        }
    }
}

/// A null window is one point wide, so beside the true value an off-by-one or a wrong sign gives a
/// different answer. The positions are in check because late move pruning reads the window, and in
/// check no pruning rule runs.
#[test]
fn a_null_window_beside_the_value_returns_the_value_in_check() {
    let stop = AtomicBool::new(false);
    let mut asked = 0;
    for fen in sample()
        .into_iter()
        .chain(support::PAWN_ENDGAMES.into_iter().map(str::to_string))
    {
        let mut b = support::position(&fen);
        let checks: Vec<Move> = generate_legal(&b)
            .iter()
            .filter(|m| b.gives_check(*m))
            .collect();
        for m in checks {
            b.make_move(m);
            let tt = no_table();
            let full = support::search(Limits::default(), &stop, &tt).node(&mut b, 1, 0);
            for (alpha, beta) in [(score::below(full), full), (full, score::above(full))] {
                let got = support::search(Limits::default(), &stop, &tt)
                    .node_window(&mut b, 1, 0, alpha, beta);
                assert_eq!(
                    got,
                    full,
                    "{fen} after {}: the window ({alpha}, {beta}) did not agree with the full one",
                    m.to_uci_chess960()
                );
            }
            b.unmake_move(m);
            asked += 1;
        }
    }
    assert!(
        asked > 0,
        "no checking move in the sample, so nothing was asked"
    );
}

/// A search may return a score outside its window, and what it stores must still be a true bound on
/// the value a full window gives. The positions are in check at depth 1, where no pruning rule runs
/// to change that value.
#[test]
fn a_stored_bound_holds_against_the_full_window_value_in_check() {
    let stop = AtomicBool::new(false);
    let (mut lower, mut upper, mut exact) = (0, 0, 0);
    for fen in sample()
        .into_iter()
        .chain(support::PAWN_ENDGAMES.into_iter().map(str::to_string))
    {
        let mut b = support::position(&fen);
        let checks: Vec<Move> = generate_legal(&b)
            .iter()
            .filter(|m| b.gives_check(*m))
            .collect();
        for m in checks {
            b.make_move(m);
            let none = no_table();
            let v = support::search(Limits::default(), &stop, &none).node(&mut b, 1, 0);
            if score::is_decisive(v) {
                b.unmake_move(m);
                continue;
            }
            let windows = [
                (-score::INFINITE, score::INFINITE),
                (score::lowered_by(v, 50), score::raised_by(v, 50)),
                (score::lowered_by(v, 301), score::lowered_by(v, 300)),
                (score::lowered_by(v, 2), score::below(v)),
                (score::below(v), v),
                (v, score::above(v)),
                (score::above(v), score::raised_by(v, 2)),
                (score::raised_by(v, 300), score::raised_by(v, 301)),
            ];
            for (alpha, beta) in windows {
                let tt = Table::new(1).expect("a one mebibyte table");
                let _ = support::search(Limits::default(), &stop, &tt)
                    .node_window(&mut b, 1, 0, alpha, beta);
                let Some(hit) = tt.probe(b.key()) else {
                    continue;
                };
                let stored = points(i32::from(hit.score.to_bits()));
                let ctx = format!(
                    "{fen} after {}, window ({alpha}, {beta}): {:?} {stored} against {v}",
                    m.to_uci_chess960(),
                    hit.bound
                );
                match hit.bound {
                    Bound::Lower => {
                        assert!(stored <= v, "{ctx}");
                        lower += 1;
                    }
                    Bound::Upper => {
                        assert!(stored >= v, "{ctx}");
                        upper += 1;
                    }
                    Bound::Exact => {
                        assert_eq!(stored, v, "{ctx}");
                        exact += 1;
                    }
                }
            }
            b.unmake_move(m);
        }
    }
    assert!(
        lower > 0 && upper > 0 && exact > 0,
        "lower {lower}, upper {upper}, exact {exact}: a kind of bound was never stored"
    );
}

/// The pruning rules read beta, so a change to the window alone can move an answer. Measure them
/// again when a change to the search is meant to move one.
#[test]
fn the_root_answers_at_the_window_depth_are_pinned() {
    let tt = no_table();
    let stop = AtomicBool::new(false);
    let got: Vec<(String, Score)> = sample()
        .iter()
        .map(|fen| {
            let mut b = support::position(fen);
            let mut s = support::search(Limits::depth(WINDOW_DEPTH), &stop, &tt);
            let best = s.run(&mut b, &mut Vec::new());
            (best.to_uci_chess960(), s.reported_score())
        })
        .collect();
    println!("depth {WINDOW_DEPTH}, no table: {got:?}");
    let want: Vec<(String, Score)> = ROOT_ANSWERS
        .iter()
        .map(|(m, s)| ((*m).to_string(), *s))
        .collect();
    assert_eq!(
        got, want,
        "a move or a score moved: re-measure it if the change meant to"
    );
}

/// Measured from the search itself at `WINDOW_DEPTH` with no table, so they show a change and do
/// not prove a move good.
const ROOT_ANSWERS: [(&str, Score); 14] = [
    ("e2e3", points(15)),
    ("d5e6", points(-25)),
    ("b4f4", points(53)),
    ("c4c5", points(-332)),
    ("d7c8q", points(509)),
    ("c3d5", points(80)),
    ("e2e3", points(15)),
    ("c2c4", points(48)),
    ("g2g3", points(15)),
    ("b2b3", points(107)),
    ("h1h7", points(513)),
    ("f1f5", points(541)),
    ("g1g3", points(542)),
    ("a1a7", points(543)),
];

/// With no table, only the window can change the count. The limit is just under the count of the
/// same search with a full window at every node.
#[test]
fn the_narrower_window_saves_nodes() {
    let tt = no_table();
    let stop = AtomicBool::new(false);
    let mut total = 0u64;
    for fen in sample() {
        let mut b = support::position(&fen);
        let mut s = support::search(Limits::depth(WINDOW_DEPTH), &stop, &tt);
        let _ = s.run(&mut b, &mut Vec::new());
        total += s.nodes();
    }
    println!(
        "depth {WINDOW_DEPTH}, {} positions, no table: {total} nodes",
        sample().len()
    );
    assert!(
        total < 17_000_000,
        "{total} nodes against the 17,337,259 the same search took with the full window everywhere"
    );
}
