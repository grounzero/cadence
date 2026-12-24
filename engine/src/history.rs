// SPDX-License-Identifier: GPL-3.0-or-later

//! The butterfly history: how well each side's quiet moves, those that are not captures or
//! promotions, have done in the search so far. A move is known here only by its two squares,
//! whatever the piece or the position.

use cadence_core::{Colour, Move};

use crate::tune::{Tunable, Tunables};

/// The largest size a score can have. The bonus scale and the reduction divisor are tuned against
/// it, so it cannot be changed alone.
pub const HISTORY_MAX: i32 = 16_384;

/// One entry for each pair of squares, which is the range of [`Move::from_to`].
pub const SPAN: usize = 1 << 12;

/// The most plies that history may change a late move's reduction by. That can cancel a reduction
/// of one or two plies, which shallow nodes give, but only adjusts a larger one.
pub const SHIFT_MAX: i32 = 2;

/// Grows with the square of the depth, because a cutoff that a deeper search found is better
/// evidence. It stops at [`HISTORY_MAX`], where one bonus already takes a score all the way to its
/// limit.
#[must_use]
pub fn bonus(tunables: &Tunables, depth: u32) -> i32 {
    let scale = u64::from(tunables.unsigned(Tunable::HistoryBonusScale));
    let scaled = u64::from(depth)
        .saturating_mul(u64::from(depth))
        .saturating_mul(scale);
    // The `min` makes the value fit an `i32`, so the fallback is never used.
    i32::try_from(scaled.min(u64::from(HISTORY_MAX.unsigned_abs()))).unwrap_or(HISTORY_MAX)
}

/// Adds the bonus, less a share of the old score that grows with the bonus's size, so old results
/// fade and a score nears its limit without passing it.
#[must_use]
pub fn apply(entry: i32, bonus: i32) -> i32 {
    let e = entry.clamp(-HISTORY_MAX, HISTORY_MAX);
    let b = bonus.clamp(-HISTORY_MAX, HISTORY_MAX);
    (e + b - e * b.abs() / HISTORY_MAX).clamp(-HISTORY_MAX, HISTORY_MAX)
}

/// The plies to take off a reduction: positive after a good history and negative after a bad one.
#[must_use]
pub fn shift(tunables: &Tunables, history: i32) -> i32 {
    // At least one, so that no tuned value can cause a division by zero.
    let ply = tunables.get(Tunable::LmrHistoryDivisor).max(1);
    (history / ply).clamp(-SHIFT_MAX, SHIFT_MAX)
}

/// Kept on the heap because it is 32 KiB, and `Search`, which holds it, is returned by value.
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

    /// Must be cleared together with the continuation and correction histories, so that all three
    /// hold what the same searches learned.
    pub fn clear(&mut self) {
        self.rows.fill(0);
    }

    #[cfg(feature = "counters")]
    #[must_use]
    pub fn is_clear(&self) -> bool {
        self.rows.iter().all(|&v| v == 0)
    }

    /// One side's scores, indexed by [`Move::from_to`].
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

    #[kani::proof]
    fn an_update_stays_in_range_and_moves_with_its_bonus() {
        let (entry, b): (i32, i32) = (kani::any(), kani::any());
        let next = apply(entry, b);
        assert!((-HISTORY_MAX..=HISTORY_MAX).contains(&next));
        let e = entry.clamp(-HISTORY_MAX, HISTORY_MAX);
        assert!(b < 0 || next >= e);
        assert!(b > 0 || next <= e);
    }

    #[kani::proof]
    fn an_update_stays_inside_the_table() {
        let mut history = History::new();
        let (side, m) = (side(), Move::from_bits(kani::any()));
        history.update(side, m, kani::any());
        assert!((-HISTORY_MAX..=HISTORY_MAX).contains(&history.get(side, m)));
    }
}
