// SPDX-License-Identifier: GPL-3.0-or-later

//! A butterfly table: one signed score per side per `from`-`to` pair.

use cadence_core::{Colour, Move};

use crate::tune::{Tunable, Tunables};

/// The scale everything else here is expressed against.
pub const HISTORY_MAX: i32 = 16_384;

/// [`Move::from_to`]'s range.
pub const SPAN: usize = 1 << 12;

/// Against a base reduction of one to six plies where the search visits.
pub const SHIFT_MAX: i32 = 2;

/// Squared because a deeper cutoff stood up to more search. Held at [`HISTORY_MAX`], where a bonus
/// moves an entry to the cap in one act, a killer slot with extra steps.
#[must_use]
pub fn bonus(tunables: &Tunables, depth: u32) -> i32 {
    let scale = u64::from(tunables.unsigned(Tunable::HistoryBonusScale));
    let scaled = u64::from(depth)
        .saturating_mul(u64::from(depth))
        .saturating_mul(scale);
    // The `min` holds the product at `HISTORY_MAX`, so the fallback is never taken.
    i32::try_from(scaled.min(u64::from(HISTORY_MAX.unsigned_abs()))).unwrap_or(HISTORY_MAX)
}

/// The step a centipawn of a move's gain in evaluation is worth to its history.
pub const EVAL_CHANGE_SCALE: i32 = 8;

/// The most one evaluation change moves an entry, an eighth of the cap.
pub const EVAL_CHANGE_CAP: i32 = HISTORY_MAX / 8;

/// What a quiet move earns from the evaluations either side of it: its mover's reading before it,
/// `then`, and the opponent's after it, `now`. Positive where the mover gained, held to the cap.
#[must_use]
pub fn eval_change_bonus(now: i32, then: i32) -> i32 {
    let gain = now.saturating_add(then).saturating_neg();
    let step = gain.saturating_mul(EVAL_CHANGE_SCALE);
    step.clamp(-EVAL_CHANGE_CAP, EVAL_CHANGE_CAP)
}

/// The bonus less the share of the entry its size claims: an ageing update, not an accumulator.
#[must_use]
pub fn apply(entry: i32, bonus: i32) -> i32 {
    let e = entry.clamp(-HISTORY_MAX, HISTORY_MAX);
    let b = bonus.clamp(-HISTORY_MAX, HISTORY_MAX);
    (e + b - e * b.abs() / HISTORY_MAX).clamp(-HISTORY_MAX, HISTORY_MAX)
}

/// Positive shortens the reduction; the caller subtracts. Total, so gateable without a search.
#[must_use]
pub fn shift(tunables: &Tunables, history: i32) -> i32 {
    // At least one, so the division is total whatever a range admits.
    let ply = tunables.get(Tunable::LmrHistoryDivisor).max(1);
    (history / ply).clamp(-SHIFT_MAX, SHIFT_MAX)
}

/// Thirty-two kibibytes, on the heap: `Search` is returned by value.
pub struct History {
    rows: Box<[i32]>,
}

impl History {
    #[must_use]
    pub fn new() -> History {
        History {
            rows: vec![0; 2 * SPAN].into_boxed_slice(),
        }
    }

    /// Called with the other learned tables: at a run's start unless a game lent them, and by
    /// `Learned::clear`.
    pub fn clear(&mut self) {
        self.rows.fill(0);
    }

    /// For the gates: whether every entry reads as a new table's.
    #[cfg(feature = "counters")]
    #[must_use]
    pub fn is_clear(&self) -> bool {
        self.rows.iter().all(|&v| v == 0)
    }

    /// A caller with no table passes an empty slice, and every move reads zero.
    #[must_use]
    pub fn side(&self, side: Colour) -> &[i32] {
        let start = side.index() * SPAN;
        &self.rows[start..start + SPAN]
    }

    #[must_use]
    pub fn get(&self, side: Colour, m: Move) -> i32 {
        self.rows[side.index() * SPAN + m.from_to()]
    }

    pub fn update(&mut self, side: Colour, m: Move, bonus: i32) {
        let i = side.index() * SPAN + m.from_to();
        self.rows[i] = apply(self.rows[i], bonus);
    }
}

impl Default for History {
    fn default() -> History {
        History::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A move that gained its mover half a pawn earns a step, one that lost it pays it, and a large
    /// change either way is held to the cap.
    #[test]
    fn an_evaluation_change_steps_the_history_within_the_cap() {
        assert_eq!(eval_change_bonus(-50, 0), 50 * EVAL_CHANGE_SCALE);
        assert_eq!(eval_change_bonus(50, 0), -50 * EVAL_CHANGE_SCALE);
        assert_eq!(eval_change_bonus(-20, 20), 0);
        assert_eq!(eval_change_bonus(-2_000, 0), EVAL_CHANGE_CAP);
        assert_eq!(eval_change_bonus(i32::MAX, i32::MAX), -EVAL_CHANGE_CAP);
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    fn side() -> Colour {
        if kani::any() {
            Colour::White
        } else {
            Colour::Black
        }
    }

    /// A bonus lies in `0..=HISTORY_MAX` and never falls as the depth rises.
    #[kani::proof]
    fn a_bonus_is_bounded_and_rises_with_depth() {
        let param = &crate::tune::PARAMS[Tunable::HistoryBonusScale as usize];
        let mut tunables = Tunables::DEFAULT;
        param.set(&mut tunables, kani::any());
        let (low, high): (u32, u32) = (kani::any(), kani::any());
        kani::assume(low <= high);
        let (less, more) = (bonus(&tunables, low), bonus(&tunables, high));
        assert!(0 <= less && less <= more && more <= HISTORY_MAX);
    }

    /// An update stays within `HISTORY_MAX` and never moves an entry against its bonus's sign.
    #[kani::proof]
    fn an_update_stays_in_range_and_moves_with_its_bonus() {
        let (entry, b): (i32, i32) = (kani::any(), kani::any());
        let next = apply(entry, b);
        assert!((-HISTORY_MAX..=HISTORY_MAX).contains(&next));
        let e = entry.clamp(-HISTORY_MAX, HISTORY_MAX);
        assert!(b < 0 || next >= e);
        assert!(b > 0 || next <= e);
    }

    /// An update reads and writes inside the table for any side and move.
    #[kani::proof]
    fn an_update_stays_inside_the_table() {
        let mut history = History::new();
        let (side, m) = (side(), Move::from_bits(kani::any()));
        history.update(side, m, kani::any());
        assert!((-HISTORY_MAX..=HISTORY_MAX).contains(&history.get(side, m)));
    }
}
