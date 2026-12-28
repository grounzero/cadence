// SPDX-License-Identifier: GPL-3.0-or-later

//! An iteration that the hard budget cuts off returns the move the last one already found, so its
//! time is wasted. The search therefore predicts when the next iteration would end, and does not
//! start one that cannot finish.

use super::{ladder, limits};
use cadence_core::Colour;
use cadence_engine::search::Limits;
use cadence_engine::time::{
    Budget, MOVE_OVERHEAD_MS, another_iteration_fits, budget, soft_for_run, starts_another,
};

/// With no increment `budget` gives a move one twenty-fifth of what is left after the overhead, so
/// this is the clock whose soft budget is `soft`.
fn clock_for(soft: u64) -> Limits {
    let wtime = 25 * soft + MOVE_OVERHEAD_MS;
    Limits {
        time: [Some(wtime), Some(wtime)],
        ..Limits::default()
    }
}

/// Read from `budget` and not written as a multiple of `soft`, because a copy of the rule would go
/// on passing after the real one changed.
fn hard_for(soft: u64) -> u64 {
    budget(&clock_for(soft), Colour::White)
        .expect("a clock gives a budget")
        .hard
}

/// The bench runs under a depth limit, where the clock must decide nothing, so the times are not
/// recorded there.
#[test]
fn the_ladder_is_recorded_under_a_clock_and_not_under_a_depth() {
    let (rungs, _) = ladder(Limits::depth(6));
    assert!(rungs.is_empty(), "a depth limit read the clock: {rungs:?}");

    let mut limits = Limits::depth(6);
    limits.movetime = Some(30_000);
    let (rungs, _) = ladder(limits);
    assert_eq!(rungs.len(), 6, "six iterations, {} rungs", rungs.len());
    assert!(
        rungs.windows(2).all(|w| w[1] >= w[0]),
        "elapsed went backwards: {rungs:?}"
    );
}

/// Below this a time shows how the machine schedules work, and not what the rule does.
const MEASURABLE_MS: u64 = 8;

/// A quarter of anything under 4 ms rounds down to nothing, so this keeps some room for the
/// shortest iterations.
const MIN_HEADROOM_MS: u64 = 3;

fn soft_for(cum: u64) -> u64 {
    cum + (cum / 4).max(MIN_HEADROOM_MS) + 1
}

/// The clock is worked out from this machine's own times, so that one iteration could start by the
/// soft budget but not finish by the hard one, and the search must not start it. Where no clock
/// does that, every iteration is checked to be sure of it.
#[test]
#[ignore = "machine-dependent: whether an iteration that cannot finish lands in the window \
            turns on the runner's speed and one position's ladder; run with --ignored"]
fn an_iteration_that_cannot_finish_is_not_started() {
    // Depth 12, because at depth 10 the search ends in 28 ms with no earlier iteration long enough
    // to measure. The `movetime` bounds the run on a slow machine.
    let mut free = Limits::depth(12);
    free.movetime = Some(3_000);
    let (rungs, _) = ladder(free);
    assert!(rungs.len() >= 3, "no ladder to read: {rungs:?}");

    // Look for a depth that ends before `soft` while the next cannot end before `hard`, and keep
    // the deepest whose `hard` is 1.5 seconds or less. The quarter that `soft_for` adds allows for
    // one run being slower than another.
    let mut window = None;
    for d in 1..rungs.len() {
        let cum = rungs[d - 1];
        let next = rungs[d] - rungs[d - 1];
        let soft = soft_for(cum);
        let hard = hard_for(soft);
        if cum >= MEASURABLE_MS && hard <= 1_500 && cum + next > hard {
            window = Some((d, soft));
        }
    }
    let Some((depth, soft)) = window else {
        // Iterations too short to measure are excused below, so at least one must be long enough,
        // or nothing was checked.
        let measurable = (1..rungs.len())
            .filter(|&d| rungs[d - 1] >= MEASURABLE_MS)
            .count();
        assert!(
            measurable > 0,
            "no rung reached {MEASURABLE_MS} ms, so the closed window was asserted over \
             nothing: {rungs:?}"
        );

        // A depth ruled out only by the limit of 1.5 seconds is one this test should have run, so
        // it fails.
        for d in 1..rungs.len() {
            let cum = rungs[d - 1];
            let next = rungs[d] - rungs[d - 1];
            let soft = soft_for(cum);
            assert!(
                cum < MEASURABLE_MS || cum + next <= hard_for(soft),
                "a depth in the window exists at {d} and only the calibration cap hid it: {rungs:?}"
            );
        }
        println!("the window is closed on this ladder, at every rung: {rungs:?}");
        return;
    };

    let (run, returned) = ladder(clock_for(soft));
    assert!(
        !run.is_empty(),
        "not one iteration completed under {soft} ms"
    );
    let last = *run.last().expect("a completed iteration");
    let cost = last
        - if run.len() >= 2 {
            run[run.len() - 2]
        } else {
            0
        };
    let wasted = returned.saturating_sub(last);

    assert!(
        last < soft,
        "the soft budget ended this search, so the window was never reached: \
         calibrated on depth {depth} of {rungs:?}, ran {run:?} against soft {soft}"
    );
    assert!(
        wasted <= cost,
        "{wasted} ms spent after the last completed iteration, which cost {cost} ms: \
         calibrated on depth {depth} of {rungs:?}, ran {run:?}, \
         soft {soft}, hard {}, returned at {returned}",
        hard_for(soft)
    );
}

/// Times measured on a middlegame position. With 153 ms gone and 9 ms gone two iterations before,
/// the next is predicted to end at 630 ms, past a hard budget of 576.
#[test]
fn an_iteration_is_started_only_when_it_is_predicted_to_finish() {
    let clocked = |hard: u64| Budget {
        soft: hard / 3,
        hard,
    };
    let ladder = [0, 0, 0, 2, 9, 46, 153];

    assert!(!another_iteration_fits(&ladder, clocked(576)));
    assert!(another_iteration_fits(&ladder, clocked(700)));
    let mut started = false;
    for hard in (100..1200).step_by(10) {
        let fits = another_iteration_fits(&ladder, clocked(hard));
        assert!(
            fits || !started,
            "hard {hard} refuses what a shorter one started"
        );
        started |= fits;
    }
    assert!(started, "no hard budget in the range started an iteration");
}

/// An iteration that cannot be predicted is started, so the search always has a move.
#[test]
fn the_rule_starts_an_iteration_whenever_it_cannot_predict() {
    let tight = Budget { soft: 1, hard: 3 };
    for rungs in [&[][..], &[0][..], &[0, 0][..], &[5, 400][..]] {
        assert!(another_iteration_fits(rungs, tight), "{rungs:?}");
    }
    // The iteration two back ended in under a millisecond, so there is no ratio to read.
    assert!(another_iteration_fits(&[0, 40, 900], tight));
}

/// Time left over from a `movetime` is lost, so stopping early saves nothing and only gives up the
/// chance that the prediction is wrong.
#[test]
fn the_rule_is_inert_where_nothing_is_saved_by_stopping() {
    let ladder = [0, 0, 0, 2, 9, 46, 153];
    let movetime = budget(&limits("movetime 200"), Colour::White).expect("budget");
    assert_eq!(movetime.soft, movetime.hard);
    assert!(another_iteration_fits(&ladder, movetime));
    // On a clock the time saved goes to later moves, so the same numbers are refused.
    assert!(!another_iteration_fits(
        &ladder,
        Budget {
            soft: movetime.hard / 3,
            hard: movetime.hard
        }
    ));
}

/// The last argument is the time pondered before a hit, and zero for a search that never pondered.
/// It must move both deadlines and change nothing else.
#[test]
fn a_search_without_a_hit_decides_as_before() {
    let ladders: [&[u64]; 5] = [
        &[1, 2, 5, 12, 30],
        &[0, 0, 0, 2, 9, 46, 153],
        &[3, 8, 20, 55, 140, 380],
        &[40, 100, 260, 700],
        &[5, 6, 7, 8, 9, 10, 11, 12, 13, 14],
    ];
    for spec in [
        "wtime 6000 btime 6000",
        "wtime 6000 btime 6000 winc 2000 binc 2000",
        "movetime 200",
    ] {
        let l = limits(spec);
        let b = budget(&l, Colour::White).expect("a budget");
        for ladder in ladders {
            for k in 1..=ladder.len() {
                let completed = &ladder[..k];
                for run in [1, 2, 4, 9] {
                    let before = completed[k - 1] < soft_for_run(&l, b, run)
                        && another_iteration_fits(completed, b);
                    assert_eq!(
                        starts_another(&l, b, completed, run, 1000, 0),
                        before,
                        "`{spec}` over {completed:?} at run {run}"
                    );
                    assert_eq!(
                        starts_another(&l, b, completed, run, 1000, 500),
                        completed[k - 1] < soft_for_run(&l, b, run) + 500
                            && another_iteration_fits(completed, b.moved(500)),
                        "`{spec}` over {completed:?} at run {run}, 500 ms pondered"
                    );
                }
            }
        }
    }
}
