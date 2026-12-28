// SPDX-License-Identifier: GPL-3.0-or-later

//! A `ponderhit` says that the opponent played the move being pondered. The search must then stop
//! exactly where one that never pondered would have with the same iteration times, and these tests
//! have a binary of their own so that no other test's search competes for the cores while they are
//! timed.

mod support;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cadence_core::Colour;
use cadence_core::position::Board;
use cadence_engine::position::Position;
use cadence_engine::search::{Limits, PonderHit};
use cadence_engine::time::{
    Budget, another_iteration_fits, drop_scale, hit_budget, soft_for_drop, soft_for_run,
};
use cadence_engine::transposition_table::Table;

use support::HEDGEHOG;

/// One of each kind of clock: no increment, an increment, a number of moves to the next time
/// control, and a fixed time for the move.
const PONDERS: [&str; 4] = [
    "ponder wtime 6000 btime 6000",
    "ponder wtime 6000 btime 6000 winc 60 binc 60",
    "ponder wtime 6000 btime 6000 movestogo 10",
    "ponder movetime 900",
];

/// From before the soft time limit to well past the hard one.
const PONDERED_MS: [u64; 4] = [150, 600, 1500, 3000];

/// The hit is timed just before the test reads the clock for `raised`, so the search may have used
/// a time up to this much earlier. Each of the two readings is rounded to a millisecond.
const TIMED_WITHIN_MS: u64 = 2;

/// How late the search may answer after a deadline, for the time between its clock checks and for a
/// busy test machine.
const LATE_MS: u64 = 150;

/// The `time` on an `info` line and the search's own record of the same iteration are read at
/// slightly different moments, so they may differ by this much.
const READ_APART_MS: u64 = 20;

fn limits(s: &str) -> Limits {
    Limits::parse(s.split_whitespace())
}

fn since(origin: Instant) -> u64 {
    u64::try_from(origin.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn info_times(out: &[u8]) -> Vec<u64> {
    String::from_utf8_lossy(out)
        .lines()
        .filter(|l| l.starts_with("info depth "))
        .map(|l| {
            let toks: Vec<&str> = l.split_whitespace().collect();
            toks.iter()
                .position(|t| *t == "time")
                .and_then(|at| toks.get(at + 1)?.parse().ok())
                .unwrap_or_else(|| panic!("no time in {l:?}"))
        })
        .collect()
}

struct Hit {
    /// When each iteration ended, from the search's own record, in milliseconds since pondering
    /// began.
    ladder: Vec<u64>,
    /// The `time` on each iteration's `info` line, counted from the same moment.
    reported: Vec<u64>,
    /// How many iterations in a row had chosen the same move, at the end of each iteration.
    runs: Vec<usize>,
    /// How far the scores so far stretch the soft time limit, at the end of each iteration, in
    /// thousandths.
    scales: Vec<u64>,
    /// When the hit was given, in milliseconds since pondering began.
    raised: u64,
    /// When the search returned, counted from the same moment.
    returned: u64,
}

fn reproduce(ponder: &str, pondered: u64) -> Hit {
    let stop = AtomicBool::new(false);
    let hit = PonderHit::new();
    let tt = Table::new(16).expect("a table");
    let mut board = Position::new(Board::from_fen(HEDGEHOG).expect("the middlegame position"));
    let mut s = support::search(limits(ponder), &stop, &tt);
    s.set_ponder_hit(&hit);
    let origin = Instant::now();
    s.set_clock_origin(origin);
    let mut out = Vec::new();
    let raised = std::thread::scope(|scope| {
        let raiser = scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(pondered));
            hit.hit();
            since(origin)
        });
        let _ = s.run(&mut board, &mut out);
        raiser.join().expect("the hit")
    });
    let returned = since(origin);
    assert!(
        !stop.load(Ordering::Relaxed),
        "the test raised stop, so this measured nothing"
    );
    let roots = s.iteration_roots();
    let runs = (1..=roots.len())
        .map(|k| {
            let last = roots[k - 1].0;
            roots[..k].iter().rev().take_while(|r| r.0 == last).count()
        })
        .collect();
    let scores: Vec<_> = roots.iter().map(|r| r.1).collect();
    let scales = (1..=scores.len())
        .map(|k| drop_scale(&scores[..k]))
        .collect();
    Hit {
        ladder: s.iterations_ms().to_vec(),
        reported: info_times(&out),
        runs,
        scales,
        raised,
        returned,
    }
}

/// How a search that never pondered would end, given the same iteration times.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// As soon as the hit comes, with this many iterations completed. A fresh search would have
    /// stopped after one of those, and answering from the deepest costs no more time.
    AtHit(usize),
    /// Between two iterations, after this many.
    After(usize),
    /// In the middle of an iteration, at the hard time limit, after this many were completed.
    AtHard(usize),
}

/// Takes the decisions one iteration at a time: for every one completed while pondering, and then
/// after each later one. `offset` is the time pondered, by which both deadlines move.
fn fresh(
    clocked: &Limits,
    ladder: &[u64],
    runs: &[usize],
    scales: &[u64],
    b: Budget,
    offset: u64,
) -> End {
    let moved = Budget {
        soft: b.soft + offset,
        hard: b.hard + offset,
    };
    let goes_on = |k: usize| {
        let soft = soft_for_run(clocked, b, runs[k - 1]);
        let soft = soft_for_drop(clocked, b, soft, scales[k - 1]) + offset;
        ladder[k - 1] < soft && another_iteration_fits(&ladder[..k], moved)
    };
    let pondered = ladder.iter().take_while(|&&t| t <= offset).count();
    for k in 1..=pondered {
        if !goes_on(k) {
            return End::AtHit(pondered);
        }
    }
    for k in pondered + 1..=ladder.len() {
        if ladder[k - 1] >= moved.hard || !goes_on(k) {
            return End::After(k);
        }
    }
    End::AtHard(ladder.len())
}

/// What the search decides after the hit rests on these times, so they must count from when
/// pondering began and not from the hit.
#[test]
fn a_ponderhit_keeps_the_iteration_times_from_the_ponder() {
    for pondered in PONDERED_MS {
        let hit = reproduce(PONDERS[0], pondered);
        assert_eq!(
            hit.ladder.len(),
            hit.reported.len(),
            "pondered {pondered} ms: the record holds {:?} against the iterations reported at {:?}",
            hit.ladder,
            hit.reported
        );
        for (own, reported) in hit.ladder.iter().zip(&hit.reported) {
            assert!(
                own.abs_diff(*reported) <= READ_APART_MS,
                "pondered {pondered} ms: the record {:?} is not timed from the ponder's start, as \
                 the reports {:?} are",
                hit.ladder,
                hit.reported
            );
        }
    }
}

/// If a fresh search would have stopped during the pondering, this one must answer at once.
/// Otherwise it must stop after the same iteration, or at the hard time limit moved by the time
/// pondered.
#[test]
fn a_ponderhit_stops_where_and_when_a_fresh_search_with_the_same_times_would() {
    for ponder in PONDERS {
        let b = hit_budget(&limits(ponder), Colour::White).expect("a ponder with a clock");
        let clocked = limits(ponder.trim_start_matches("ponder "));
        for pondered in PONDERED_MS {
            let hit = reproduce(ponder, pondered);
            let completed = hit.runs.len();
            assert_eq!(
                hit.ladder.len(),
                completed,
                "`{ponder}` pondered {pondered} ms: {} times recorded for {completed} completed \
                 iterations",
                hit.ladder.len()
            );
            let ends =
                |offset: u64| fresh(&clocked, &hit.ladder, &hit.runs, &hit.scales, b, offset);
            let matches =
                (hit.raised.saturating_sub(TIMED_WITHIN_MS)..=hit.raised).any(|offset| match ends(
                    offset,
                ) {
                    End::AtHit(n) => n == completed && hit.returned <= hit.raised + LATE_MS,
                    End::After(n) => {
                        n == completed && hit.returned <= hit.ladder[n - 1].max(offset) + LATE_MS
                    }
                    End::AtHard(n) => {
                        n == completed
                            && hit.returned + LATE_MS >= offset + b.hard
                            && hit.returned <= offset + b.hard + LATE_MS
                    }
                });
            assert!(
                matches,
                "`{ponder}` pondered {pondered} ms, hit at {} ms, returned at {} ms after \
                 {completed} iterations at {:?}; a fresh search with these times and {b:?} from \
                 the hit ends {:?}",
                hit.raised,
                hit.returned,
                hit.ladder,
                ends(hit.raised)
            );
        }
    }
}
