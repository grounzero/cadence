// SPDX-License-Identifier: GPL-3.0-or-later

//! The quiescence search reads the transposition table before it evaluates, but takes no score from
//! it on the principal variation. It stores its own result as a bound at depth 0, and never as an
//! exact score.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::{Move, generate_legal};
use cadence_engine::score::Score;
use cadence_engine::search::{Limits, Search};
use cadence_engine::transposition_table::{Bound, StoredScore, Table};
use support::table;

// Both sides can capture here, neither is in check, and no mate is near.
use cadence_engine::score::points;
use support::MIDDLEGAME;

/// Far from what this position is worth, so that only the table can have given it.
const PLANTED: i16 = 777;

/// Returns the score at depth 0 and ply 1, and how many nodes the table ended.
fn quiesce(tt: &Table, fen: &str, alpha: Score, beta: Score) -> (Score, u64) {
    let stop = AtomicBool::new(false);
    let mut b = support::position(fen);
    let mut s = Search::new(&stop, tt);
    let value = s.node_window(&mut b, 0, 1, alpha, beta);
    (value, s.quiescence_table_cutoffs())
}

fn key(fen: &str) -> u64 {
    support::position(fen).key()
}

fn planted(fen: &str, score: i16, bound: Bound) -> Table {
    let tt = table();
    tt.store(key(fen), Move::NULL, score, 0, bound);
    tt
}

#[test]
fn a_null_window_takes_a_planted_bound_and_a_full_window_does_not() {
    let lower = planted(MIDDLEGAME, PLANTED, Bound::Lower);
    assert_eq!(
        quiesce(&lower, MIDDLEGAME, points(99), points(100)),
        (points(i32::from(PLANTED)), 1)
    );
    let upper = planted(MIDDLEGAME, -PLANTED, Bound::Upper);
    assert_eq!(
        quiesce(&upper, MIDDLEGAME, points(-100), points(-99)),
        (-points(i32::from(PLANTED)), 1)
    );
    // The stored bound is above this beta too, so only the open window can keep it from being used.
    let (value, cutoffs) = quiesce(&lower, MIDDLEGAME, points(-1_000), points(500));
    assert_ne!(
        value,
        points(i32::from(PLANTED)),
        "a full window took the table's bound"
    );
    assert_eq!(cutoffs, 0);
}

#[test]
fn an_entry_that_keeps_only_its_move_gives_no_cutoff() {
    let (empty, _) = quiesce(&table(), MIDDLEGAME, points(99), points(100));
    for bound in [Bound::Lower, Bound::Upper, Bound::Exact] {
        let tt = planted(MIDDLEGAME, StoredScore::MOVE_ONLY.to_bits(), bound);
        assert_eq!(
            quiesce(&tt, MIDDLEGAME, points(99), points(100)),
            (empty, 0),
            "{bound:?}"
        );
    }
}

#[test]
fn a_clock_of_ninety_takes_no_cutoff_from_the_table() {
    let late = "2rq1rk1/pb2bppp/1pn1pn2/8/2BP4/2N1PN2/PPQ2PPP/2R2RK1 w - - 90 60";
    let tt = planted(late, PLANTED, Bound::Lower);
    let (value, cutoffs) = quiesce(&tt, late, points(99), points(100));
    assert_ne!(value, points(i32::from(PLANTED)));
    assert_eq!(cutoffs, 0);
}

#[test]
fn a_late_quiescence_result_gives_an_earlier_visit_no_cutoff() {
    let late = "2rq1rk1/pb2bppp/1pn1pn2/8/2BP4/2N1PN2/PPQ2PPP/2R2RK1 w - - 90 60";
    assert_eq!(key(late), key(MIDDLEGAME));
    for (first, expected) in [(late, 0), (MIDDLEGAME, 1)] {
        let tt = table();
        let _ = quiesce(&tt, first, points(-1_000), points(-999));
        assert!(tt.probe(key(first)).is_some(), "{first}");
        let (_, cutoffs) = quiesce(&tt, MIDDLEGAME, points(-1_000), points(-999));
        assert_eq!(cutoffs, expected, "{first}");
    }
}

/// Even a score inside the window must be stored as a bound. The evaluation is stored with it, so
/// that it need not be worked out again.
#[test]
fn quiescence_stores_a_bound_by_beta_at_depth_0_with_its_evaluation() {
    for (alpha, beta, bound) in [
        (-1_000, -999, Some(Bound::Lower)),
        (999, 1_000, Some(Bound::Upper)),
        (-1_000, 1_000, None),
    ] {
        let tt = table();
        let (value, _) = quiesce(&tt, MIDDLEGAME, points(alpha), points(beta));
        let hit = tt
            .probe(key(MIDDLEGAME))
            .expect("quiescence stored nothing");
        assert_eq!(hit.depth, 0, "({alpha}, {beta})");
        assert_ne!(hit.bound, Bound::Exact, "({alpha}, {beta})");
        if let Some(bound) = bound {
            assert_eq!((hit.bound, hit.score.read(1)), (bound, Some(value)));
        }
        assert!(
            hit.eval.is_some(),
            "({alpha}, {beta}): no evaluation stored"
        );
    }
}

#[test]
fn a_second_quiescence_search_reads_the_evaluations_the_first_stored() {
    let tt = table();
    let reads = || {
        let stop = AtomicBool::new(false);
        let mut b = support::position(MIDDLEGAME);
        let mut s = Search::new(&stop, &tt);
        let _ = s.node_window(&mut b, 0, 1, points(-1_000), points(1_000));
        s.table_evals()
    };
    let first = reads();
    let second = reads();
    assert!(
        second > first,
        "{second} table evaluations, against {first} cold"
    );
}

/// At a count of 98 half-moves every child of the root can reach the fifty-move draw, so its score
/// would be wrong at a lower count. The main search and the quiescence search must then both store
/// only the move.
#[test]
fn a_result_that_reaches_the_fifty_move_draw_keeps_only_its_move() {
    let late = "7k/8/8/8/8/8/8/KQ6 w - - 98 1";
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut b = support::position(late);
    let mut s = support::search(Limits::depth(6), &stop, &tt);
    let _ = s.run(&mut b, &mut Vec::new());
    let mut seen = 0;
    for m in generate_legal(&b).iter() {
        b.make_move(m);
        if let Some(hit) = tt.probe(b.key()) {
            let stored = (hit.depth, hit.score);
            assert_eq!(stored, (0, StoredScore::MOVE_ONLY), "after {m:?}");
            seen += 1;
        }
        b.unmake_move(m);
    }
    assert!(seen > 0, "no child of the root was stored");
}
