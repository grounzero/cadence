// SPDX-License-Identifier: GPL-3.0-or-later

//! Decides how much of the clock a move may use. It never reads a clock: the `go` limits and the
//! finished iterations' times and scores are passed in, so it can be tested as arithmetic.

use cadence_core::Colour;

use crate::score::{self, Score, is_decisive};

/// What a `go` command asked for, which the search only reads. `None` means the command did not
/// give that limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    /// Stop after the iteration of this depth.
    pub depth: Option<u32>,
    pub nodes: Option<u64>,
    /// Milliseconds to spend on this move, whatever the clock says.
    pub movetime: Option<u64>,
    /// Give no answer before `stop`.
    pub infinite: bool,
    /// Search on the opponent's time. No time limit applies, because the opponent has not moved yet
    /// and an answer now would come before it was asked for.
    pub ponder: bool,
    /// Milliseconds left, indexed by `Colour`.
    pub time: [Option<u64>; 2],
    /// Milliseconds gained with each move, indexed by `Colour`.
    pub inc: [Option<u64>; 2],
    pub movestogo: Option<u32>,
    /// Stop once an iteration proves mate in this many moves or fewer.
    pub mate: Option<u32>,
    /// Milliseconds kept back from every move's time. `None` means `MOVE_OVERHEAD_MS`.
    pub move_overhead: Option<u64>,
    /// Milliseconds a move costs on the clock beyond the engine's own thinking. The UCI session
    /// measures it, and `go` never sets it.
    pub lag: Option<u64>,
    /// The game's move number, which the UCI session sets. [`moves_left`] works out from it how
    /// many moves the clock must still pay for.
    pub move_number: Option<u32>,
}

impl Limits {
    #[must_use]
    pub fn depth(depth: u32) -> Limits {
        Limits {
            depth: Some(depth),
            ..Limits::default()
        }
    }

    #[must_use]
    pub fn infinite() -> Limits {
        Limits {
            infinite: true,
            ..Limits::default()
        }
    }

    #[must_use]
    pub fn clock(&self, us: Colour) -> Option<(u64, u64)> {
        self.time[us.index()].map(|t| (t, self.inc[us.index()].unwrap_or(0)))
    }

    /// Whether the `go` named either side's clock. Where it named only the opponent's, the engine's
    /// own time is taken as zero and not as unlimited.
    #[must_use]
    pub fn is_clocked(&self) -> bool {
        self.time.iter().chain(self.inc.iter()).any(Option::is_some) || self.movestogo.is_some()
    }
}

/// Covers the time a move loses in reaching the GUI, in waiting for the system to run the engine's
/// threads, and in the GUI's own clock. The `Move Overhead` option replaces it.
pub const MOVE_OVERHEAD_MS: u64 = 5;

/// With no increment, enough time is kept back to pay the lag of every move up to this one. It is
/// some way past the longest game without an increment that the engine has played online.
pub const MOVES_LEFT_HORIZON: u64 = 150;

/// Time is kept back for at least this many moves to come, so that a game near or past
/// [`MOVES_LEFT_HORIZON`] still has some for its end.
pub const MOVES_LEFT_FLOOR: u64 = 60;

/// The most that one move's lag may count for, so that a single long delay does not set the whole
/// clock aside.
pub const MAX_LAG_READING_MS: u64 = 500;

/// An unknown move number counts as move 1, which keeps the most time back.
#[must_use]
pub fn moves_left(move_number: Option<u32>) -> u64 {
    let number = u64::from(move_number.unwrap_or(1));
    MOVES_LEFT_HORIZON
        .saturating_sub(number)
        .max(MOVES_LEFT_FLOOR)
}

/// Moves the running lag a quarter of the way to the new `reading`. The first reading is used as it
/// is.
#[must_use]
pub fn fold_lag(lag: Option<u64>, reading: u64) -> u64 {
    let reading = reading.min(MAX_LAG_READING_MS);
    match lag {
        None => reading,
        Some(lag) => (lag * 3 + reading) / 4,
    }
}

/// Two deadlines, in milliseconds from the start of the search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    /// No new iteration starts after this.
    pub soft: u64,
    /// The search stops here, even in the middle of an iteration.
    pub hard: u64,
}

impl Budget {
    /// Moves both deadlines later by `offset`, the time spent pondering before a `ponderhit`.
    #[must_use]
    pub fn moved(self, offset: u64) -> Budget {
        Budget {
            soft: self.soft.saturating_add(offset),
            hard: self.hard.saturating_add(offset),
        }
    }
}

/// `None` means there is no time limit, or none yet: a pondering search gets one from `hit_budget`
/// when the `ponderhit` comes. A `movetime` is used even when a clock is given as well.
#[must_use]
pub fn budget(limits: &Limits, us: Colour) -> Option<Budget> {
    // A search on the opponent's time has no limit until a `ponderhit` brings one, which
    // `hit_budget` works out.
    if limits.ponder {
        return None;
    }
    let overhead = limits.move_overhead.unwrap_or(MOVE_OVERHEAD_MS);
    if let Some(movetime) = limits.movetime {
        let t = movetime.saturating_sub(overhead);
        return Some(Budget { soft: t, hard: t });
    }
    if !limits.is_clocked() {
        return None;
    }
    // Only the opponent's clock may have been given, and then the engine's own time is not known.
    // It is taken as zero, which is safe: the search returns after its first iteration.
    let (time, inc) = limits.clock(us).unwrap_or((0, 0));
    // With no increment and no `movestogo` the clock gains nothing back, and every later move will
    // lose the lag again. That much is set aside before this move takes its share.
    let reserve = if inc == 0 && limits.movestogo.is_none() {
        moves_left(limits.move_number).saturating_mul(limits.lag.unwrap_or(0))
    } else {
        0
    };
    let avail = time.saturating_sub(overhead).saturating_sub(reserve);
    let cap = avail / 2;
    let share = match limits.movestogo {
        Some(mtg) => avail / u64::from(mtg.max(1)),
        None => avail / 25,
    };
    // Every move pays the overhead, so only the part of the increment above it is time gained. The
    // sums saturate, so that a huge clock or increment cannot overflow them.
    let gained = inc.saturating_sub(overhead);
    let soft = share.saturating_add(gained.saturating_mul(3) / 4).min(cap);
    let hard = soft.saturating_mul(3).min(cap);
    Some(Budget { soft, hard })
}

/// The time limit that a `ponderhit` brings, worked out as if the search had never been pondering.
/// `None` for a search that is not pondering.
#[must_use]
pub fn hit_budget(limits: &Limits, us: Colour) -> Option<Budget> {
    if !limits.ponder {
        return None;
    }
    let clocked = Limits {
        ponder: false,
        ..*limits
    };
    budget(&clocked, us)
}

/// The share of the soft budget to use, in thousandths, once the last 1, 2, 3 to 4, 5 to 8, or 9 or
/// more iterations have agreed on the best move. Each value is proportional to how often one more
/// iteration then changed the move in self-play, with the first two cases measured together.
pub const STABILITY_SCALE: [u64; 5] = [1936, 1936, 1704, 1590, 738];

/// How often a self-play search stopped between iterations in each of those cases. Weighted by
/// these, [`STABILITY_SCALE`] averages 1000, so it moves time from one move to another without
/// changing what a game uses.
pub const STABILITY_CALLS: [u64; 5] = [1221, 289, 398, 895, 8467];

// The average may be off by half a thousandth, which is the table's own rounding. Without this
// check, a change to one value could alter the average time spent unnoticed.
const _: () = {
    let (mut spent, mut calls, mut i) = (0, 0, 0);
    while i < STABILITY_SCALE.len() {
        spent += STABILITY_SCALE[i] * STABILITY_CALLS[i];
        calls += STABILITY_CALLS[i];
        i += 1;
    }
    assert!(spent.abs_diff(1000 * calls) * 2 <= calls);
};

/// A run of zero, where no iteration has finished yet, counts as the first case.
fn stability_bin(run: usize) -> usize {
    match run {
        0..=1 => 0,
        2 => 1,
        3..=4 => 2,
        5..=8 => 3,
        _ => 4,
    }
}

/// The soft budget once the last `run` iterations have agreed on the best move, never past the hard
/// one. A `movetime` means exactly that time, so it is not scaled.
#[must_use]
pub fn soft_for_run(limits: &Limits, budget: Budget, run: usize) -> u64 {
    if limits.movetime.is_some() {
        return budget.soft;
    }
    let scale = STABILITY_SCALE[stability_bin(run)];
    (budget.soft.saturating_mul(scale) / 1000).min(budget.hard)
}

/// The last iteration's score is compared with the average of up to this many before it.
pub const DROP_WINDOW: usize = 4;

/// Thousandths of the soft budget added for each centipawn the score has fallen.
pub const DROP_STEP: u64 = 5;

/// The most that a falling score can stretch the soft budget, in thousandths. The hard budget still
/// limits it.
pub const DROP_SCALE_MAX: u64 = 1600;

/// How far a falling score stretches the soft budget, in thousandths. `scores` holds each
/// iteration's score, oldest first, and only the last `DROP_WINDOW + 1` are read.
#[must_use]
pub fn drop_scale(scores: &[Score]) -> u64 {
    let Some((&last, before)) = scores.split_last() else {
        return 1000;
    };
    let window = &before[before.len().saturating_sub(DROP_WINDOW)..];
    if window.is_empty() || is_decisive(last) || window.iter().any(|&s| is_decisive(s)) {
        return 1000;
    }
    let sum: i64 = window.iter().map(|&s| i64::from(score::value(s))).sum();
    let reference = sum / i64::try_from(window.len()).unwrap_or(1);
    let fall = u64::try_from(reference - i64::from(score::value(last))).unwrap_or(0);
    let stretch = fall.saturating_mul(DROP_STEP);
    stretch.saturating_add(1000).min(DROP_SCALE_MAX)
}

/// The soft budget stretched by `scale` thousandths, never past the hard one. A `movetime` means
/// exactly that time, so it is not stretched.
#[must_use]
pub fn soft_for_drop(limits: &Limits, budget: Budget, soft: u64, scale: u64) -> u64 {
    if limits.movetime.is_some() {
        return soft;
    }
    let stretched = soft.saturating_mul(scale) / 1000;
    stretched.clamp(soft.min(budget.hard), budget.hard)
}

/// Predicts when the next iteration would end from how fast the iterations have been growing. The
/// growth must be read over two iterations and never one, because quick and slow iterations
/// alternate and a single step misleads.
#[must_use]
pub fn another_iteration_fits(completed: &[u64], budget: Budget) -> bool {
    if budget.hard <= budget.soft {
        return true;
    }
    let n = completed.len();
    if n < 3 {
        return true;
    }
    let elapsed = completed[n - 1];
    let two_back = completed[n - 3];
    if two_back == 0 {
        return true;
    }
    // The effective branching factor (EBF) is how many times longer each iteration takes than the
    // one before, so two iterations give its square. The ratio is scaled by a million so that its
    // square root comes out in thousandths.
    let ebf_milli = (elapsed.saturating_mul(1_000_000) / two_back).isqrt();
    let predicted = elapsed.saturating_mul(ebf_milli) / 1_000;
    predicted <= budget.hard
}

/// `completed` holds the time at which each iteration ended. `offset` is the time spent pondering
/// before a `ponderhit`, and zero otherwise, so that a pondering search decides as a fresh one with
/// the same times would.
#[must_use]
pub fn starts_another(
    limits: &Limits,
    budget: Budget,
    completed: &[u64],
    run: usize,
    scale: u64,
    offset: u64,
) -> bool {
    let Some(&elapsed) = completed.last() else {
        return true;
    };
    let soft = soft_for_drop(limits, budget, soft_for_run(limits, budget, run), scale);
    let soft = soft.saturating_add(offset);
    elapsed < soft && another_iteration_fits(completed, budget.moved(offset))
}

#[cfg(kani)]
mod proofs {
    use super::*;

    fn limits() -> Limits {
        Limits {
            movetime: kani::any(),
            ponder: kani::any(),
            time: [kani::any(), kani::any()],
            inc: [kani::any(), kani::any()],
            movestogo: kani::any(),
            move_overhead: kani::any(),
            lag: kani::any(),
            move_number: kani::any(),
            ..Limits::default()
        }
    }

    fn side() -> Colour {
        if kani::any() {
            Colour::White
        } else {
            Colour::Black
        }
    }

    /// A pondering search gets no budget. For any other, the soft limit is never past the hard one,
    /// and the hard one never past the clock less the overhead.
    #[kani::proof]
    #[kani::unwind(6)]
    fn a_budget_stays_inside_the_clock() {
        let (limits, us) = (limits(), side());
        if limits.ponder {
            assert!(budget(&limits, us).is_none());
        }
        let hit = Limits {
            ponder: false,
            ..limits
        };
        let overhead = hit.move_overhead.unwrap_or(MOVE_OVERHEAD_MS);
        if let Some(b) = budget(&hit, us) {
            assert!(b.soft <= b.hard);
            match hit.movetime {
                Some(t) => assert!(b.hard == t.saturating_sub(overhead)),
                None => {
                    let time = hit.time[us.index()].unwrap_or(0);
                    assert!(b.hard <= time.saturating_sub(overhead));
                }
            }
        }
    }

    /// The same holds for the budget a `ponderhit` brings, which only a pondering search has.
    #[kani::proof]
    #[kani::unwind(6)]
    fn the_hit_budget_stays_inside_the_clock() {
        let (limits, us) = (limits(), side());
        let hit = hit_budget(&limits, us);
        assert!(limits.ponder || hit.is_none());
        if let Some(b) = hit {
            let overhead = limits.move_overhead.unwrap_or(MOVE_OVERHEAD_MS);
            assert!(b.soft <= b.hard);
            match limits.movetime {
                Some(t) => assert!(b.hard == t.saturating_sub(overhead)),
                None => {
                    let time = limits.time[us.index()].unwrap_or(0);
                    assert!(b.hard <= time.saturating_sub(overhead));
                }
            }
        }
    }

    #[kani::proof]
    fn the_run_scale_stays_under_the_hard_budget() {
        let b = Budget {
            soft: kani::any(),
            hard: kani::any(),
        };
        kani::assume(b.soft <= b.hard);
        assert!(soft_for_run(&limits(), b, kani::any()) <= b.hard);
    }
}
