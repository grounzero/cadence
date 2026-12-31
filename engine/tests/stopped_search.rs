// SPDX-License-Identifier: GPL-3.0-or-later

//! What a search stopped by its node limit reports: the score of the last finished iteration, or
//! zero where no root move finished. The value a stopped node hands back is not a score and must
//! never reach the report.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::generate_legal;
use cadence_engine::score::{ABORTED, points};
use cadence_engine::search::Limits;
use support::{MIDDLEGAME, searched, table};

/// A stop is aimed inside the iteration after each depth up to this one.
const DEPTH: u32 = 4;

fn limited(nodes: u64) -> Limits {
    Limits {
        nodes: Some(nodes),
        ..Limits::default()
    }
}

/// The stop lands halfway into the next iteration, whose unfinished result must not be reported.
#[test]
fn a_stop_inside_an_iteration_reports_the_last_finished_one() {
    for fen in support::standard_fens() {
        for depth in 1..=DEPTH {
            let finished = searched(&mut support::position(&fen), Limits::depth(depth));
            let next = searched(&mut support::position(&fen), Limits::depth(depth + 1));
            assert!(
                next.nodes >= finished.nodes + 2,
                "{fen}: depth {depth} leaves no node to stop at"
            );
            let nodes = finished.nodes + (next.nodes - finished.nodes) / 2;
            let stopped = searched(&mut support::position(&fen), limited(nodes));
            assert_eq!(stopped.depth, depth, "{fen}: stopped at {nodes} nodes");
            assert_eq!(
                stopped.score, finished.score,
                "{fen}: depth {depth}, stopped at {nodes} nodes"
            );
        }
    }
}

#[test]
fn a_stopped_node_returns_the_marker() {
    let stop = AtomicBool::new(false);
    for nodes in [1, 2, 50] {
        let tt = table();
        let mut search = support::search(limited(nodes), &stop, &tt);
        let mut board = support::position(MIDDLEGAME);
        let value = search.node_window(&mut board, DEPTH, 1, points(-50), points(50));
        assert_eq!(value, ABORTED, "stopped at {nodes} nodes");
    }
}

/// The one node is spent before any root move has a score, so the first move is all there is to
/// report, with a score of zero.
#[test]
fn a_stop_before_any_move_finishes_reports_zero() {
    for fen in support::standard_fens() {
        let mut board = support::position(&fen);
        let stopped = searched(&mut board, limited(1));
        assert_eq!(stopped.depth, 0, "{fen}: an iteration finished");
        assert_eq!(
            stopped.score,
            points(0),
            "{fen}: a score with no move finished"
        );
        assert_eq!(stopped.pv, [stopped.best], "{fen}");
        assert!(generate_legal(&board).contains(stopped.best), "{fen}");
    }
}
