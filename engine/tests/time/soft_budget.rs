// SPDX-License-Identifier: GPL-3.0-or-later

//! After the soft budget no new iteration starts. It shrinks as the best move stands for more
//! iterations, and stretches when the score falls.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cadence_core::position::Board;
use cadence_core::{Colour, START_FEN, generate_legal};
use cadence_engine::position::Position;
use cadence_engine::score::{self, MATE, Score, points};
use cadence_engine::search::{Limits, PonderHit, Search};
use cadence_engine::time::{
    DROP_SCALE_MAX, DROP_STEP, DROP_WINDOW, MOVE_OVERHEAD_MS, MOVES_LEFT_FLOOR, MOVES_LEFT_HORIZON,
    STABILITY_CALLS, STABILITY_SCALE, another_iteration_fits, budget, drop_scale, soft_for_drop,
    soft_for_run, starts_another,
};
use cadence_engine::transposition_table::Table;

use super::{
    HASH_MB, INCS, MTG, TIMES, assert_the_run_is_the_trailing_one, clocked, limits, searched,
    sudden_death,
};
use crate::support::{self, HEDGEHOG};

fn scores<const N: usize>(numbers: [i32; N]) -> [Score; N] {
    numbers.map(points)
}

/// The edges of every bin of the scale, the values either side of them, and the extremes.
const RUNS: [usize; 12] = [0, 1, 2, 3, 4, 5, 8, 9, 10, 20, 100, usize::MAX];

#[test]
fn the_scaled_budget_never_passes_the_hard_one() {
    for time in TIMES {
        for inc in INCS {
            for mtg in MTG {
                let l = clocked(time, inc, mtg);
                let b = budget(&l, Colour::White).expect("a clock gives a budget");
                for run in RUNS {
                    let soft = soft_for_run(&l, b, run);
                    assert!(
                        soft <= b.hard,
                        "run {run} at {time}+{inc}, {mtg:?} to go: soft {soft} over hard {}",
                        b.hard
                    );
                }
            }
        }
    }
}

/// The scale takes time from a move the search has settled and gives it to one it has not.
#[test]
fn a_short_run_gets_more_of_the_soft_budget_than_a_long_one() {
    for l in [clocked(60_000, 0, None), clocked(8_000, 80, None)] {
        let b = budget(&l, Colour::White).expect("a clock gives a budget");
        let (short, long) = (soft_for_run(&l, b, 1), soft_for_run(&l, b, 9));
        assert!(
            short > long,
            "a run of one gets {short} ms and a run of nine {long} ms of a soft budget of {}",
            b.soft
        );
    }
}

#[test]
fn the_scaled_budget_never_grows_with_the_run() {
    assert!(
        STABILITY_SCALE.windows(2).all(|w| w[0] >= w[1]),
        "the table rises with the run: {STABILITY_SCALE:?}"
    );
    for time in TIMES {
        for inc in INCS {
            for mtg in MTG {
                let l = clocked(time, inc, mtg);
                let b = budget(&l, Colour::White).expect("a clock gives a budget");
                for w in RUNS.windows(2) {
                    let (shorter, longer) = (soft_for_run(&l, b, w[0]), soft_for_run(&l, b, w[1]));
                    assert!(
                        longer <= shorter,
                        "at {time}+{inc}, {mtg:?} to go: run {} gets {longer}, run {} {shorter}",
                        w[1],
                        w[0]
                    );
                }
            }
        }
    }
}

/// The scale is meant to move time between moves and not to spend more, so over the calls it was
/// measured on it must average one.
#[test]
fn the_scale_averages_one_over_the_calls_it_was_read_on() {
    let calls: u64 = STABILITY_CALLS.iter().sum();
    let spent: u64 = STABILITY_SCALE
        .iter()
        .zip(STABILITY_CALLS)
        .map(|(&k, c)| k * c)
        .sum();
    assert!(
        spent.abs_diff(1000 * calls) * 2 <= calls,
        "the table spends {spent} thousandths over {calls} calls, against {} at one",
        1000 * calls
    );
}

/// A `movetime` is exactly the time to spend, so no run changes it, even beside a clock it
/// overrides.
#[test]
fn a_movetime_is_not_scaled() {
    for spec in [
        "movetime 1",
        "movetime 200",
        "movetime 5000",
        "wtime 60000 btime 60000 movetime 500",
    ] {
        let l = limits(spec);
        let b = budget(&l, Colour::White).expect("a movetime gives a budget");
        for run in RUNS {
            assert_eq!(soft_for_run(&l, b, run), b.soft, "`{spec}` at run {run}");
        }
    }
}

/// The iterations searched while pondering are of the same position, so their run and their times
/// must survive the hit.
#[test]
fn the_run_survives_a_ponderhit() {
    let stop = AtomicBool::new(false);
    let hit = PonderHit::new();
    let tt = Table::new(HASH_MB).expect("a table");
    let mut board = Position::new(Board::from_fen(HEDGEHOG).expect("the middlegame position"));
    let mut s = support::search(limits("ponder wtime 20000 btime 20000"), &stop, &tt);
    s.set_ponder_hit(&hit);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(200));
            hit.hit();
        });
        s.run(&mut board, &mut std::io::sink());
    });

    assert!(
        !stop.load(Ordering::Relaxed),
        "the test raised stop, so this measured nothing"
    );
    assert_eq!(
        s.iteration_roots().len(),
        s.completed_depth() as usize,
        "the hit dropped iterations from the run: {:?}",
        s.iteration_roots()
    );
    assert_eq!(
        s.iterations_ms().len(),
        s.iteration_roots().len(),
        "the hit dropped iteration times: {:?} against {:?}",
        s.iterations_ms(),
        s.iteration_roots()
    );
    assert!(
        s.iterations_ms().first().is_some_and(|&ms| ms < 200),
        "no iteration completed before the hit, so nothing crossed it: {:?}",
        s.iterations_ms()
    );
    assert_the_run_is_the_trailing_one(&s);
}

/// The clock runs from when `go` was read, which can be well before the search begins. Here it
/// started a second early with 200 ms to spend, so the search must answer at its first look at the
/// clock.
#[test]
fn the_budget_is_spent_from_the_clock_origin() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut s = Search::new(&stop, &tt);
    s.set_limits(limits("movetime 200"));
    let origin = Instant::now()
        .checked_sub(Duration::from_secs(1))
        .expect("a clock running a second");
    s.set_clock_origin(origin);
    let start = Instant::now();
    let mut b = Position::new(Board::from_fen(START_FEN).unwrap());
    let best = s.run(&mut b, &mut std::io::sink());
    assert!(generate_legal(&b).contains(best));
    assert!(
        start.elapsed() < Duration::from_millis(100),
        "took {:?} with its clock spent",
        start.elapsed()
    );
}

#[test]
fn a_score_that_holds_or_rises_keeps_the_budget() {
    let cases: [&[Score]; 6] = [
        &[],
        &scores([40]),
        &scores([30, 30, 30, 30, 30]),
        &scores([0, 10, 20, 30, 40]),
        &scores([-200, -100, 0]),
        &scores([25, 25]),
    ];
    for scores in cases {
        assert_eq!(drop_scale(scores), 1000, "{scores:?}");
    }
}

/// The fall is measured from the average of the scores before the last one.
#[test]
fn a_falling_score_stretches_the_budget_by_its_fall() {
    assert_eq!(
        drop_scale(&scores([50, 50, 50, 50, 10])),
        1000 + 40 * DROP_STEP
    );
    assert_eq!(
        drop_scale(&scores([20, 40, 60, 80, 30])),
        1000 + 20 * DROP_STEP
    );
    assert_eq!(drop_scale(&scores([100, 90])), 1000 + 10 * DROP_STEP);
}

/// Without a cap one iteration's bad score could spend the whole hard budget.
#[test]
fn the_stretch_is_capped() {
    assert_eq!(
        drop_scale(&scores([500, 500, 500, 500, -500])),
        DROP_SCALE_MAX
    );
    assert_eq!(drop_scale(&scores([2000, -2000])), DROP_SCALE_MAX);
}

/// Only a few iterations before the last are compared with it, so an older score must not count,
/// however far away it is.
#[test]
fn the_reference_is_the_window_before_the_last_iteration() {
    let mut scores = vec![points(-1000); 3];
    scores.extend([points(0); DROP_WINDOW]);
    scores.push(points(0));
    assert_eq!(drop_scale(&scores), 1000, "{scores:?}");
    let mut scores = vec![points(1000); 3];
    scores.extend([points(0); DROP_WINDOW]);
    scores.push(points(0));
    assert_eq!(drop_scale(&scores), 1000, "{scores:?}");
}

/// A mate score is not on the centipawn scale, so a change to or from one is not a fall that can be
/// measured.
#[test]
fn a_decisive_score_stretches_nothing() {
    for scores in [
        [points(0), points(0), points(0), score::lowered_by(MATE, 10)],
        [
            score::lowered_by(MATE, 10),
            score::lowered_by(MATE, 10),
            score::lowered_by(MATE, 10),
            points(0),
        ],
        [points(0), points(0), points(0), score::raised_by(-MATE, 10)],
    ] {
        assert_eq!(drop_scale(&scores), 1000, "{scores:?}");
    }
}

#[test]
fn a_larger_fall_never_gets_less() {
    let mut last = 0;
    for fall in 0..400 {
        let scale = drop_scale(&scores([100, 100, 100, 100, 100 - fall]));
        assert!(scale >= last, "a fall of {fall} got {scale} after {last}");
        assert!(
            (1000..=DROP_SCALE_MAX).contains(&scale),
            "{scale} at a fall of {fall}"
        );
        last = scale;
    }
}

#[test]
fn the_stretched_budget_stays_under_the_hard_one() {
    for time in TIMES {
        for inc in INCS {
            for mtg in MTG {
                let l = clocked(time, inc, mtg);
                let b = budget(&l, Colour::White).expect("a clock gives a budget");
                for scale in [1000, 1001, 1200, DROP_SCALE_MAX] {
                    let soft = soft_for_drop(&l, b, b.soft, scale);
                    assert!(soft >= b.soft.min(b.hard), "{scale} shortened {time}+{inc}");
                    assert!(
                        soft <= b.hard,
                        "{scale} at {time}+{inc}: {soft} over {}",
                        b.hard
                    );
                }
            }
        }
    }
    let l = clocked(60_000, 0, None);
    let b = budget(&l, Colour::White).expect("a clock gives a budget");
    assert!(
        soft_for_drop(&l, b, b.soft, DROP_SCALE_MAX) > b.soft,
        "the largest stretch gave nothing over a soft budget of {}",
        b.soft
    );
}

#[test]
fn a_movetime_is_not_stretched() {
    for spec in ["movetime 200", "wtime 60000 btime 60000 movetime 500"] {
        let l = limits(spec);
        let b = budget(&l, Colour::White).expect("a movetime gives a budget");
        assert_eq!(
            soft_for_drop(&l, b, b.soft, DROP_SCALE_MAX),
            b.soft,
            "`{spec}`"
        );
    }
}

/// The tests above call the rule directly, and this one checks that the search gives it the scores
/// it recorded.
#[test]
fn the_search_reads_the_scale_of_its_own_iterations() {
    searched(HEDGEHOG, Limits::depth(7), |s, _| {
        let scores: Vec<Score> = s.iteration_roots().iter().map(|&(_, v)| v).collect();
        assert_eq!(s.drop_scale(), drop_scale(&scores), "{scores:?}");
    });
}

/// The decision must turn exactly where the stretched soft budget ends, moved by the time pondered.
#[test]
fn starts_another_honours_the_scale() {
    for time in TIMES {
        for inc in INCS {
            for mtg in MTG {
                let l = clocked(time, inc, mtg);
                let b = budget(&l, Colour::White).expect("a clock gives a budget");
                for run in [1, 2, 4, 9] {
                    for scale in [1000, 1300, DROP_SCALE_MAX] {
                        let soft = soft_for_drop(&l, b, soft_for_run(&l, b, run), scale);
                        for offset in [0, 500] {
                            let at = soft + offset;
                            assert!(
                                at == 0 || starts_another(&l, b, &[at - 1], run, scale, offset),
                                "{time}+{inc} at run {run}, {scale}: stopped at {}",
                                at - 1
                            );
                            assert!(
                                !starts_another(&l, b, &[at], run, scale, offset),
                                "{time}+{inc} at run {run}, {scale}: went on at {at}"
                            );
                        }
                    }
                }
            }
        }
    }
}

/// A hit moves both deadlines by the time pondered, so the answer must be the same with and without
/// one.
#[test]
fn a_falling_score_goes_on_where_a_steady_one_stops() {
    let l = limits("wtime 6000 btime 6000");
    let b = budget(&l, Colour::White).expect("a clock gives a budget");
    let scale = drop_scale(&scores([30, 30, 30, 30, -70]));
    for run in [1, 2, 4, 9] {
        let soft = soft_for_run(&l, b, run);
        assert!(
            soft_for_drop(&l, b, soft, scale) > soft,
            "no room to stretch under {b:?} at run {run}"
        );
        for offset in [0, 150, 1500] {
            let completed = [soft + offset];
            assert!(
                !starts_another(&l, b, &completed, run, 1000, offset),
                "a steady score went on at run {run}, {offset} ms pondered"
            );
            assert!(
                starts_another(&l, b, &completed, run, scale, offset),
                "a falling score stopped at run {run}, {offset} ms pondered"
            );
        }
    }
}

/// The stretch moves only the soft budget, so an iteration predicted to pass the hard one must
/// still not be started.
#[test]
fn the_prediction_stops_the_largest_stretch() {
    let l = limits("wtime 6000 btime 6000");
    let b = budget(&l, Colour::White).expect("a clock gives a budget");
    for run in [1, 2, 4, 9] {
        let stretched = soft_for_drop(&l, b, soft_for_run(&l, b, run), DROP_SCALE_MAX);
        for offset in [0, 500] {
            let elapsed = soft_for_run(&l, b, run) + offset;
            let completed = [elapsed / 100, elapsed / 10, elapsed];
            assert!(
                elapsed < stretched + offset,
                "the soft budget alone stops {elapsed} at run {run}"
            );
            assert!(
                !another_iteration_fits(&completed, b.moved(offset)),
                "{completed:?} fits {b:?} moved by {offset}"
            );
            assert!(
                !starts_another(&l, b, &completed, run, DROP_SCALE_MAX, offset),
                "{completed:?} went on at run {run}, {offset} ms pondered"
            );
        }
    }
}

/// With no increment every move still to come loses the lag, the time a move costs outside the
/// engine, so that much is kept back. The count of moves left has a floor, which holds however late
/// the game is.
#[test]
fn sudden_death_keeps_back_the_lag_of_the_moves_left() {
    for move_number in [1, 40, 80, 200, 400] {
        for time in [300, 1_000, 2_000, 10_000, 60_000] {
            let b = sudden_death(time, Some(50), move_number);
            let kept = MOVE_OVERHEAD_MS + MOVES_LEFT_FLOOR * 50;
            assert!(
                b.hard <= time.saturating_sub(kept),
                "{time} ms at move {move_number}: a hard budget of {} leaves less than {kept}",
                b.hard
            );
        }
    }
}

/// The move on which the clock runs out, where every move spends its whole hard budget and `extra`
/// more, and loses `lag` as well.
fn move_run_out_on(time: u64, overhead: u64, lag: u64, extra: u64) -> u64 {
    let mut clock = time;
    let mut move_number = 1;
    loop {
        let mut l = limits(&format!("wtime {clock} btime {clock}"));
        l.lag = Some(lag);
        l.move_number = Some(u32::try_from(move_number).expect("a move number in range"));
        l.move_overhead = Some(overhead);
        let b = budget(&l, Colour::White).expect("a clock gives a budget");
        let cost = b.hard + extra + lag;
        if cost > clock {
            return move_number;
        }
        clock -= cost;
        move_number += 1;
    }
}

/// A clock with no increment is planned to last to the horizon, even where every move spends its
/// whole hard budget. The last case adds the few milliseconds a first iteration can overrun by,
/// which a `Move Overhead` of a second must cover.
#[test]
fn a_clock_with_no_increment_lasts_to_the_horizon() {
    for time in [60_000, 180_000] {
        for lag in [50, 70, 100] {
            for overhead in [MOVE_OVERHEAD_MS, 1_000] {
                let out = move_run_out_on(time, overhead, lag, 0);
                assert!(
                    out >= MOVES_LEFT_HORIZON,
                    "{time} ms, lag {lag}, overhead {overhead}: out on move {out}"
                );
            }
            let out = move_run_out_on(time, 1_000, lag, 3);
            assert!(
                out > MOVES_LEFT_HORIZON,
                "{time} ms, lag {lag}, 3 ms a move more: out on move {out}"
            );
        }
    }
}

/// More moves are likely left early in a game, so more is kept back for their lag.
#[test]
fn an_early_move_keeps_back_more_than_a_late_one() {
    let early = sudden_death(10_000, Some(50), 1);
    let late = sudden_death(10_000, Some(50), 100);
    assert!(
        early.soft < late.soft,
        "{early:?} at move 1, {late:?} at move 100"
    );
}

/// Time is kept back for lag only on a clock that gains nothing, and only once a lag has been
/// measured.
#[test]
fn an_increment_or_an_unmeasured_lag_leaves_the_budget_as_it_was() {
    for go in [
        "wtime 2000 btime 2000 winc 100 binc 100",
        "wtime 2000 btime 2000",
    ] {
        let plain = limits(go);
        let mut lagged = plain;
        lagged.move_number = Some(80);
        if go.contains("winc") {
            lagged.lag = Some(50);
        }
        assert_eq!(
            budget(&lagged, Colour::White),
            budget(&plain, Colour::White),
            "{go}"
        );
    }
    let mut counted = limits("wtime 2000 btime 2000 movestogo 10");
    let plain = counted;
    counted.lag = Some(50);
    counted.move_number = Some(80);
    assert_eq!(
        budget(&counted, Colour::White),
        budget(&plain, Colour::White),
        "movestogo"
    );
}
