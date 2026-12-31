// SPDX-License-Identifier: GPL-3.0-or-later

//! When the singular question is asked, the score it compares with and how deep it searches. The
//! last test shows that whole searches extend and cut because of it.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::{MAX_PLY, Move, generate_legal};
use cadence_engine::bench;
use cadence_engine::score;
use cadence_engine::search::{
    Limits, child_depth, singular_admission, singular_beta, verification_depth,
};
use cadence_engine::transposition_table::{Bound, Hit, StoredScore};
use cadence_engine::tune::{Tunable, Tunables};
use support::table;

const DEFAULT: Tunables = Tunables::DEFAULT;

fn hit(mv: Move, score: i16, depth: u8, bound: Bound) -> Hit {
    Hit {
        mv,
        score: StoredScore::from_bits(score),
        depth,
        bound,
        eval: None,
    }
}

fn shallowest() -> u32 {
    DEFAULT.unsigned(Tunable::SingularDepth)
}

/// In centipawns for each ply of depth.
fn margin() -> i32 {
    DEFAULT.get(Tunable::SingularMargin)
}

/// Each case starts from an entry that is admitted and breaks one condition, so that no condition
/// can hide behind another. The three checks for a decided score overlap, so the cases after the
/// mate separate them where that is possible.
#[test]
fn admission_refuses_each_condition_alone() {
    let b = support::position(&support::standard_fen("kiwipete"));
    let m = generate_legal(&b).as_slice()[0];
    let d = shallowest() + 2;
    let near = u8::try_from(d - 3).expect("a small depth");
    let s_beta = singular_beta(score::points(100), d, margin());
    for bound in [Bound::Lower, Bound::Exact] {
        let entry = Some(hit(m, 100, near, bound));
        assert_eq!(singular_admission(entry, d, 1, &DEFAULT), Some(s_beta));
    }
    let lower = |mv, depth| Some(hit(mv, 100, depth, Bound::Lower));
    let refused = [
        ("no entry", None, d, 1),
        ("no move", lower(Move::NULL, near), d, 1),
        (
            "an upper bound",
            Some(hit(m, 100, near, Bound::Upper)),
            d,
            1,
        ),
        ("four plies short", lower(m, near - 1), d, 1),
        ("too shallow", lower(m, near), shallowest() - 1, 1),
        ("the root", lower(m, near), d, 0),
    ];
    for (why, entry, depth, ply) in refused {
        assert_eq!(
            singular_admission(entry, depth, ply, &DEFAULT),
            None,
            "{why}"
        );
    }
    let mate = score::to_tt(score::mate_in(5), 1);
    let entry = Some(hit(m, mate, near, Bound::Lower));
    assert_eq!(singular_admission(entry, d, 1, &DEFAULT), None, "a mate");
    // The stored score is just short of a decided loss, and the margin takes the singular beta over
    // the edge.
    let edge = score::above(-score::TB_WIN_IN_MAX_PLY);
    let stored = score::to_tt(edge, 1);
    assert!(!score::is_decisive(edge));
    assert!(score::is_decisive(singular_beta(edge, d, margin())));
    let entry = Some(hit(m, stored, near, Bound::Lower));
    assert_eq!(singular_admission(entry, d, 1, &DEFAULT), None, "the edge");
    // The lowest score that counts as a decided win.
    let top = score::to_tt(score::TB_WIN_IN_MAX_PLY, 1);
    let entry = Some(hit(m, top, near, Bound::Lower));
    assert_eq!(
        singular_admission(entry, d, 1, &DEFAULT),
        None,
        "the stored edge"
    );
    // Read at so deep a ply, a tablebase score does not look decided, and neither does its
    // singular beta. Only the score as it was written still shows what it is.
    for decided in [score::tb_win_in(4), score::tb_loss_in(30)] {
        let stored = score::to_tt(decided, 1);
        let read = score::from_tt(stored, 254);
        assert!(score::is_decisive(score::from_tt(stored, 0)), "{decided}");
        assert!(!score::is_decisive(read), "{decided} at ply 254");
        assert!(
            !score::is_decisive(singular_beta(read, d, margin())),
            "{decided}"
        );
        let entry = Some(hit(m, stored, near, Bound::Lower));
        assert_eq!(
            singular_admission(entry, d, 254, &DEFAULT),
            None,
            "{decided} read at ply 254"
        );
    }
    // A net's search admits this entry, so only the constants can refuse it.
    let entry = Some(hit(m, 100, near, Bound::Lower));
    let hce = Tunables::HCE;
    assert_eq!(singular_admission(entry, d, 1, &hce), None, "handcrafted");
}

#[test]
fn the_singular_beta_is_the_stored_score_less_the_margin_a_ply() {
    for (tt_score, depth, margin) in [(0, 6, 2), (100, 8, 2), (-250, 9, 4), (1_000, 20, 6)] {
        let want = score::points(tt_score - margin * i32::try_from(depth).expect("a depth"));
        assert_eq!(singular_beta(score::points(tt_score), depth, margin), want);
    }
    let lowest = score::points(i32::MIN);
    assert_eq!(
        singular_beta(lowest, u32::MAX, 8),
        lowest,
        "total at the extremes"
    );
}

/// At a depth of 0 the quiescence search would answer, and it does not know that a move is left
/// out.
#[test]
fn the_verification_runs_at_half_the_depth_below_the_node() {
    for depth in 0..=u32::try_from(MAX_PLY).expect("a ply") {
        assert_eq!(
            verification_depth(depth),
            (depth.saturating_sub(1) / 2).max(1),
            "{depth}"
        );
    }
    for depth in shallowest()..=20 {
        for ext in [0, 1] {
            assert!(child_depth(depth, ext) >= shallowest() - 1);
        }
    }
}

/// The depth must be past the one where the question is first asked, or nothing here would act.
#[test]
fn the_rule_fires_over_the_bench_positions() {
    let stop = AtomicBool::new(false);
    let (mut tests, mut extended, mut cut) = (0, 0, 0);
    for fen in bench::positions().into_iter().take(6) {
        let tt = table();
        let mut b = support::netted(fen);
        let mut s = support::search(Limits::depth(10), &stop, &tt);
        s.run(&mut b, &mut Vec::new());
        tests += s.singular_tests();
        extended += s.singular_extensions();
        cut += s.multicut_cutoffs();
    }
    assert!(tests > 100, "only {tests} verifications");
    assert!(extended > 10, "only {extended} extensions");
    assert!(cut > 0, "no multicut");
}
