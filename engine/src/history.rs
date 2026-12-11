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

/// The number of quiet moves tried before a cutoff at which each one's debit is half the bonus.
pub const MALUS_HALF: i32 = 8;

/// The debit each quiet move tried before a cutoff takes, shrinking as more were tried. A node that
/// tried many spreads the blame thinner, since the cutter was found late among them.
#[must_use]
pub fn malus(bonus: i32, tried: usize) -> i32 {
    let tried = i32::try_from(tried).unwrap_or(i32::MAX);
    bonus.saturating_mul(MALUS_HALF) / MALUS_HALF.saturating_add(tried)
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

    /// Half the bonus at the half count, less with more tried, and never more than the bonus.
    #[test]
    fn the_malus_shrinks_with_the_quiets_tried() {
        let bonus = HISTORY_MAX;
        assert_eq!(malus(bonus, 0), bonus);
        assert_eq!(malus(bonus, 8), bonus / 2);
        for tried in 0..64 {
            let (now, next) = (malus(bonus, tried), malus(bonus, tried + 1));
            assert!(next <= now, "{tried} tried");
            assert!((0..=bonus).contains(&now), "{tried} tried");
        }
        assert_eq!(malus(0, 5), 0);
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
