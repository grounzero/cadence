// SPDX-License-Identifier: GPL-3.0-or-later

//! `ProbCut` ends a node early when a capture, searched less deeply, already scores well above
//! beta. The counters these tests read never affect the search, so they can be compared exactly.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_engine::score::{self, MATE_IN_MAX_PLY, mate_in, points};
use cadence_engine::search::{Limits, bound_for, probcut_bound};
use cadence_engine::transposition_table::Bound;
use cadence_engine::tune::Tunables;
use support::table;

/// The parameters a net's search starts from, used here only to test `probcut_bound`. The searches
/// below score with the handcrafted evaluation, which reads parameters of its own.
const DEFAULT: &Tunables = &Tunables::DEFAULT;

/// Far enough past the rule's smallest depth that it is tried at several depths, and still quick in
/// a debug build.
const GATE_DEPTH: u32 = 8;

/// Calls `check` only once the search is known to have reached the depth asked for.
fn searched(fen: &str, check: impl FnOnce(&cadence_engine::search::Search<'_>)) {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut b = support::position(fen);
    let mut s = support::search(Limits::depth(GATE_DEPTH), &stop, &tt);
    let best = s.run(&mut b, &mut Vec::new());
    assert!(!best.is_null(), "{fen}: no move");
    assert_eq!(
        s.completed_depth(),
        GATE_DEPTH,
        "{fen}: the search did not complete depth {GATE_DEPTH}"
    );
    check(&s);
}

/// Each of these gives many cuts, over a hundred when they were counted, so a small change to the
/// search cannot leave none. The start position gives one at most, so it is not used.
fn fens() -> [String; 2] {
    [
        "r4rk1/1pp1qppp/p1np1n2/2b1p1B1/2B1P1b1/P1NP1N2/1PP1QPPP/R4RK1 w - - 0 10".to_string(),
        support::standard_fen("kiwipete"),
    ]
}

/// Both counts are needed, because a rule that is tried but never cuts does nothing.
#[test]
fn a_middlegame_search_cuts_through_the_capture_probe() {
    for fen in fens() {
        searched(&fen, |s| {
            assert!(
                s.probcut_attempts() > 0,
                "{fen}: depth {GATE_DEPTH} searched {} nodes and never ran the probe",
                s.nodes()
            );
            assert!(
                s.probcut_cutoffs() > 0,
                "{fen}: the probe ran at {} nodes and never cut",
                s.probcut_attempts()
            );
        });
    }
}

/// The quiescence search only chooses which captures get the reduced search. A cut without that
/// search would rest on a score from captures alone.
#[test]
fn every_cut_is_a_reduced_search_that_ran() {
    for fen in fens() {
        searched(&fen, |s| {
            assert!(
                s.probcut_searches() > 0,
                "{fen}: the probe ran at {} nodes and never passed a capture to the reduced search",
                s.probcut_attempts()
            );
            assert!(
                s.probcut_cutoffs() <= s.probcut_searches(),
                "{fen}: {} cuts from {} reduced searches",
                s.probcut_cutoffs(),
                s.probcut_searches()
            );
        });
    }
}

/// A node on the principal variation needs an exact score, and this rule gives only a bound. The
/// Kiwipete position is not used, because whether it has such a node changes with the evaluation.
#[test]
fn the_full_window_refuses_the_probe() {
    searched(&fens()[0], |s| {
        assert!(
            s.probcut_refused_by_window() > 0,
            "no full-window node met the probe's other conditions, so this tree presented no case"
        );
    });
}

#[test]
fn the_bound_refuses_what_the_rule_may_not_touch() {
    let deep = 64;
    let raised = probcut_bound(DEFAULT, Some(points(0)), deep, points(0), points(1))
        .expect("a deep null-window node is admitted");
    assert!(
        raised > points(1),
        "the raised beta {raised} is not above beta"
    );

    assert_eq!(
        probcut_bound(DEFAULT, None, deep, points(0), points(1)),
        None,
        "no static reading, which is in check"
    );
    assert_eq!(
        probcut_bound(DEFAULT, Some(points(0)), deep, points(-100), points(100)),
        None,
        "a full window"
    );
    assert_eq!(
        probcut_bound(DEFAULT, Some(points(0)), 0, points(0), points(1)),
        None,
        "the horizon"
    );

    let beta = mate_in(3);
    assert_eq!(
        probcut_bound(DEFAULT, Some(points(0)), deep, score::below(beta), beta),
        None,
        "beta on the mate scale"
    );
    let beta = score::below(MATE_IN_MAX_PLY);
    assert_eq!(
        probcut_bound(DEFAULT, Some(points(0)), deep, score::below(beta), beta),
        None,
        "a raised beta that crosses onto the mate scale"
    );

    // The rule has a smallest depth and no largest one.
    let first = (0..=deep)
        .find(|&d| probcut_bound(DEFAULT, Some(points(0)), d, points(0), points(1)).is_some())
        .expect("some depth admits");
    assert!(
        (first..=deep)
            .all(|d| probcut_bound(DEFAULT, Some(points(0)), d, points(0), points(1)).is_some()),
        "admission is not monotone in depth"
    );
}

/// A score can fall outside the window that was searched, and `bound_for` says what it then proves:
/// that the true score is at least that, at most that, or exactly that.
#[test]
fn a_fail_soft_value_carries_the_bound_its_window_says() {
    assert_eq!(
        bound_for(points(10), points(0), points(10)),
        Bound::Lower,
        "at beta"
    );
    assert_eq!(
        bound_for(points(11), points(0), points(10)),
        Bound::Lower,
        "past beta"
    );
    assert_eq!(
        bound_for(points(5), points(0), points(10)),
        Bound::Exact,
        "inside the window"
    );
    assert_eq!(
        bound_for(points(0), points(0), points(10)),
        Bound::Upper,
        "at the alpha it started with"
    );
    assert_eq!(
        bound_for(points(-5), points(0), points(10)),
        Bound::Upper,
        "below it"
    );
}
