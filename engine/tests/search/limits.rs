// SPDX-License-Identifier: GPL-3.0-or-later

//! Limits.

use std::sync::atomic::AtomicBool;

use cadence_core::{START_FEN, generate_legal};
use cadence_engine::search::Limits;

use super::pv_bound;
use crate::support::{self, searched as search, table};

#[test]
fn the_node_limit_stops_the_search() {
    let fen = support::standard_fen("kiwipete");
    // A limit under depth one's cost stops inside the first iteration, which reports no completed
    // depth and plays the best fully searched root move.
    let depth_one = search(&mut support::position(&fen), Limits::depth(1)).nodes;
    for n in [100u64, 1000, 5000, 20_000, 4 * depth_one] {
        let mut b = support::position(&fen);
        let limits = Limits {
            nodes: Some(n),
            ..Limits::default()
        };
        let r = search(&mut b, limits);
        assert!(r.nodes <= n, "nodes {n}: searched {}", r.nodes);
        assert!(
            generate_legal(&b).contains(r.best),
            "nodes {n}: {:?}",
            r.best
        );
        assert_eq!(
            r.depth >= 1,
            depth_one < n,
            "nodes {n}: depth {} with depth one costing {depth_one}",
            r.depth
        );
    }
    // A limit too small for one iteration still yields a legal move.
    let mut b = support::position(&fen);
    let limits = Limits {
        nodes: Some(1),
        ..Limits::default()
    };
    let r = search(&mut b, limits);
    assert!(generate_legal(&b).contains(r.best));
}

/// A count past any mate the search can score once overflowed: a debug build panicked and a release
/// build stopped after one ply.
#[test]
fn a_mate_count_past_the_ply_bound_searches_on() {
    for n in [1 << 30, u32::MAX] {
        let limits = Limits {
            depth: Some(4),
            mate: Some(n),
            ..Limits::default()
        };
        let r = search(&mut support::position(START_FEN), limits);
        assert_eq!(r.depth, 4, "go mate {n}");
    }
}

/// An abort as the second line starts leaves the first one finished, and its whole line is what the
/// search answers with, the reply a ponder move is read from included.
#[test]
fn an_abort_in_the_first_iteration_keeps_the_finished_lines_reply() {
    // The knight forks king and queen with check, and the check extends the reply into the line.
    let fen = "2q3k1/8/8/3N4/8/8/8/4K3 w - - 0 1";
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut one = support::search(Limits::depth(1), &stop, &tt);
    one.run(&mut support::position(fen), &mut std::io::sink());
    assert!(one.pv().len() >= 2, "no reply in the line: {:?}", one.pv());
    let tt = table();
    let limits = Limits {
        nodes: Some(one.nodes() + 1),
        ..Limits::default()
    };
    let mut two = support::search(limits, &stop, &tt);
    two.set_multipv(2);
    two.run(&mut support::position(fen), &mut std::io::sink());
    assert_eq!(two.completed_depth(), 0, "the first iteration finished");
    assert_eq!(two.pv(), one.pv());
}

/// The store asserts in a debug build that the search has not stopped, and `ABORTED` lies outside
/// every score, so a stored one would also fail its own check; these stops land at every ply.
#[test]
fn a_stopped_search_stores_no_aborted_value() {
    let fen = "4k3/pppp4/8/8/8/8/PPPPPPPP/RNBQKBNR w KQ - 0 1";
    let mut b = support::position(fen);
    let stop = AtomicBool::new(false);
    for i in 0..30u64 {
        let n = 1000 + 350 * i * i;
        let tt = table();
        let mut sink = Vec::new();
        let limits = Limits {
            nodes: Some(n),
            ..Limits::default()
        };
        let mut s = support::search(limits, &stop, &tt);
        s.run(&mut b, &mut sink);
        assert!(
            s.nodes() >= n,
            "nodes {n}: finished at {} without stopping",
            s.nodes()
        );
    }
}

#[test]
fn the_depth_limit_is_exact() {
    let mut b = support::position(START_FEN);
    for depth in [1, 2, 5] {
        let r = search(&mut b, Limits::depth(depth));
        assert_eq!(r.depth, depth);
        assert!(
            r.pv.len() <= pv_bound(depth),
            "pv {:?} longer than depth {depth} can extend to",
            r.pv
        );
    }
}

/// A finished search's verdict is its last iteration's move, score and depth, as the iteration
/// record holds them.
#[test]
fn the_verdict_is_the_last_completed_iteration() {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut s = support::search(Limits::depth(5), &stop, &tt);
    let best = s.run(&mut support::position(START_FEN), &mut std::io::sink());
    let verdict = s.verdict().expect("five iterations completed");
    assert_eq!(verdict.depth, 5);
    assert_eq!(verdict.mv, best);
    assert_eq!(
        s.iteration_roots().last(),
        Some(&(verdict.mv, verdict.score))
    );
}

/// A search stopped inside its first iteration still plays a move, but has no verdict.
#[test]
fn a_search_stopped_in_its_first_iteration_has_no_verdict() {
    let fen = support::standard_fen("kiwipete");
    let stop = AtomicBool::new(false);
    let tt = table();
    let limits = Limits {
        nodes: Some(100),
        ..Limits::default()
    };
    let mut s = support::search(limits, &stop, &tt);
    let best = s.run(&mut support::position(&fen), &mut std::io::sink());
    assert!(!best.is_null(), "a move is still played");
    assert_eq!(s.verdict(), None);
}
