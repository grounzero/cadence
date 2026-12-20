// SPDX-License-Identifier: GPL-3.0-or-later

//! What a search stopped by its node limit reports: the last finished iteration's score, or zero
//! where no root move finished. A stopped node hands back a value no rule may read as a score.

mod support;

use cadence_core::generate_legal;
use cadence_engine::score::points;
use cadence_engine::search::Limits;
use support::searched;

/// The deepest iteration a stop is aimed past.
const DEPTH: u32 = 4;

fn limited(nodes: u64) -> Limits {
    Limits {
        nodes: Some(nodes),
        ..Limits::default()
    }
}

/// The stop lands halfway into the next iteration, whose half-searched moves score nothing. So the
/// score is the finished iteration's at every depth, in a middlegame, an ending and a check.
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

/// One node is spent before any root move's reply returns, so no move has a score. The report is
/// then zero and the line is the first move alone.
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
