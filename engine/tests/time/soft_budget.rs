// SPDX-License-Identifier: GPL-3.0-or-later

//! The soft budget scaled by the run of iterations on one move.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cadence_core::position::Board;
use cadence_core::{Colour, START_FEN, generate_legal};
use cadence_engine::position::Position;
use cadence_engine::score::{MATE, Score};
use cadence_engine::search::{Limits, PonderHit, Search};
use cadence_engine::time::{
    DROP_SCALE_MAX, DROP_STEP, DROP_WINDOW, MOVE_OVERHEAD_MS, MOVES_LEFT_FLOOR, MOVES_LEFT_HORIZON,
    STABILITY_CALLS, STABILITY_SCALE, another_iteration_fits, budget, drop_scale, soft_for_drop,
    soft_for_run, starts_another,
};
use cadence_engine::tt::Table;

use super::{
    HASH_MB, INCS, MTG, TIMES, assert_the_run_is_the_trailing_one, clocked, limits, searched,
    sudden_death,
};
use crate::support::{self, HEDGEHOG};

/// Every bin's edges and either side of them, with the extremes.
const RUNS: [usize; 12] = [0, 1, 2, 3, 4, 5, 8, 9, 10, 20, 100, usize::MAX];

/// The ceiling a move can spend is today's whatever the run, with or without an increment.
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

/// The scale moves time from a move the search has settled to one it has not, so a move that has
/// just changed must be given more than one that has stood nine iterations.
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

/// A longer run is never given more, at any clock, and the table itself never rises.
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

/// Over the calls it was computed from the table spends the soft budget on average, so the expected
/// spend per move is today's.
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

/// A `movetime` is the time to spend, so no run changes it, even beside a clock it overrides.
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

/// The iterations pondered searched the same position, so the run they built and their times survive
/// the hit; a new search clearing them is `the_entries_do_not_survive_into_the_next_search`.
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

/// The budget is spent from when `go` was read, so a search whose clock started a second before
/// it, with 200 ms to spend, answers at its first clock check.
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

/// A score that holds or rises is no reason to think longer, at any length of search.
#[test]
fn a_score_that_holds_or_rises_keeps_the_budget() {
    let cases: [&[Score]; 6] = [
        &[],
        &[40],
        &[30, 30, 30, 30, 30],
        &[0, 10, 20, 30, 40],
        &[-200, -100, 0],
        &[25, 25],
    ];
    for scores in cases {
        assert_eq!(drop_scale(scores), 1000, "{scores:?}");
    }
}

/// Forty centipawns under the window's average is forty steps.
#[test]
fn a_falling_score_stretches_the_budget_by_its_fall() {
    assert_eq!(drop_scale(&[50, 50, 50, 50, 10]), 1000 + 40 * DROP_STEP);
    assert_eq!(drop_scale(&[20, 40, 60, 80, 30]), 1000 + 20 * DROP_STEP);
    assert_eq!(drop_scale(&[100, 90]), 1000 + 10 * DROP_STEP);
}

/// A collapse is bounded, so one iteration's score cannot spend the hard budget on its own.
#[test]
fn the_stretch_is_capped() {
    assert_eq!(drop_scale(&[500, 500, 500, 500, -500]), DROP_SCALE_MAX);
    assert_eq!(drop_scale(&[2000, -2000]), DROP_SCALE_MAX);
}

/// Only the window before the last iteration is the reference, so an old score left behind
/// does not count.
#[test]
fn the_reference_is_the_window_before_the_last_iteration() {
    let mut scores = vec![-1000; 3];
    scores.extend([0; DROP_WINDOW]);
    scores.push(0);
    assert_eq!(drop_scale(&scores), 1000, "{scores:?}");
    let mut scores = vec![1000; 3];
    scores.extend([0; DROP_WINDOW]);
    scores.push(0);
    assert_eq!(drop_scale(&scores), 1000, "{scores:?}");
}

/// A mate score is not a margin on the evaluation's scale, so it stretches nothing.
#[test]
fn a_decisive_score_stretches_nothing() {
    for scores in [
        [0, 0, 0, MATE - 10],
        [MATE - 10, MATE - 10, MATE - 10, 0],
        [0, 0, 0, -MATE + 10],
    ] {
        assert_eq!(drop_scale(&scores), 1000, "{scores:?}");
    }
}

/// A larger fall is never given less time.
#[test]
fn a_larger_fall_never_gets_less() {
    let mut last = 0;
    for fall in 0..400 {
        let scale = drop_scale(&[100, 100, 100, 100, 100 - fall]);
        assert!(scale >= last, "a fall of {fall} got {scale} after {last}");
        assert!(
            (1000..=DROP_SCALE_MAX).contains(&scale),
            "{scale} at a fall of {fall}"
        );
        last = scale;
    }
}

/// The stretched budget gives more than the soft one where there is room, and never passes the
/// hard one at any clock.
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

/// A `movetime` is the time to spend, so no fall changes it.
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

/// What the search reads is the rule over its own recorded scores, at a hand-built middlegame.
#[test]
fn the_search_reads_the_scale_of_its_own_iterations() {
    searched(HEDGEHOG, Limits::depth(7), |s, _| {
        let scores: Vec<Score> = s.iteration_roots().iter().map(|&(_, v)| v).collect();
        assert_eq!(s.drop_scale(), drop_scale(&scores), "{scores:?}");
    });
}

/// At every clock and run the decision turns where the soft budget stretched by `scale` ends, moved
/// by the time pondered.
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

/// With the same times a falling score starts the iteration a steady one stops before, and after a
/// hit too, both deadlines moved by the time pondered.
#[test]
fn a_falling_score_goes_on_where_a_steady_one_stops() {
    let l = limits("wtime 6000 btime 6000");
    let b = budget(&l, Colour::White).expect("a clock gives a budget");
    let scale = drop_scale(&[30, 30, 30, 30, -70]);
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

/// The largest stretch leaves the prediction against the hard deadline in force: an iteration
/// predicted not to finish is not started, though the stretched soft budget would allow it.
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

/// The next iteration starts only if it is predicted to end within one and a half times the
/// stretched soft budget and inside hard, both moved by the time pondered.
#[test]
fn the_next_iteration_is_predicted_against_the_stretched_budget() {
    let (mut refused, mut started) = (0, 0);
    for time in TIMES {
        for inc in INCS {
            for mtg in MTG {
                let l = clocked(time, inc, mtg);
                let b = budget(&l, Colour::White).expect("a clock gives a budget");
                for run in [1, 2, 4, 9] {
                    for scale in [1000, 1300, DROP_SCALE_MAX] {
                        let soft = soft_for_drop(&l, b, soft_for_run(&l, b, run), scale);
                        // Soft equal to hard predicts nothing, and within a few milliseconds of
                        // soft the rounding decides.
                        if b.hard <= b.soft || soft * 3 / 2 <= b.soft {
                            continue;
                        }
                        let end = (soft * 3 / 2).min(b.hard);
                        for offset in [0, 500] {
                            // A ladder of t / 4, t / 2 and t predicts 2t exactly, an EBF of 2.
                            let under = (end + offset) / 8 * 8;
                            for (predicted, goes) in [(under, true), (under + 8, false)] {
                                let t = predicted / 2;
                                if t < 4 || t >= soft + offset || predicted > b.hard + offset {
                                    continue;
                                }
                                let completed = [t / 4, t / 2, t];
                                assert_eq!(
                                    starts_another(&l, b, &completed, run, scale, offset),
                                    goes,
                                    "{time}+{inc} at run {run}, {scale}: {completed:?} against an \
                                     end of {end} moved by {offset}"
                                );
                                if goes {
                                    started += 1;
                                } else {
                                    refused += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(
        refused > 0 && started > 0,
        "{refused} refused and {started} started, so the bound was met on one side only"
    );

    // A `movetime` is the time to spend, so no prediction refuses its next iteration.
    let l = limits("movetime 500");
    let b = budget(&l, Colour::White).expect("a movetime gives a budget");
    let completed = [b.soft / 40, b.soft / 20, b.soft * 4 / 5];
    assert!(
        starts_another(&l, b, &completed, 9, 1000, 0),
        "{completed:?} under `movetime 500`"
    );
}

/// With no increment every move left pays the lag again, so a move never spends the time the
/// floor's moves will lose to it, however late the game.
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

/// The move a clock with no increment runs out on, from the first, when every move spends its
/// whole hard budget and `extra` more and loses `lag` besides.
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

/// Spending the whole hard budget every move, a clock with no increment pays every move before
/// the horizon at any lag it has read. With a first iteration's few milliseconds on top, a `Move
/// Overhead` of a second carries it past the horizon too.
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

/// The reserve is for a clock that gains nothing back, and a lag not yet measured keeps nothing.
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
