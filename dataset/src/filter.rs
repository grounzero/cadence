// SPDX-License-Identifier: GPL-3.0-or-later

//! The positions every reader of a game leaves out, and the ply bands it counts them by, so the
//! writer's extraction and the converter cannot count them differently.

use crate::constants::{DECIDED_BOUND, FIRST_PLY, LAST_PLY, MATE_BOUND};

/// Plies of the game proper in one band of the counts.
pub const PLY_BAND: usize = 10;

/// The last band holds every ply past it.
pub const PLY_BANDS: usize = 30;

/// Why a position is left out: the first reason that holds, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dropped {
    Outside,
    InCheck,
    Noisy,
    NoScore,
    Decided,
}

/// The band a ply is counted in.
#[must_use]
pub fn ply_band(ply: usize) -> usize {
    (ply / PLY_BAND).min(PLY_BANDS - 1)
}

/// A score at or past the bound, of either sign.
#[must_use]
pub fn is_mate(score: i32) -> bool {
    score.unsigned_abs() >= u32::from(MATE_BOUND.unsigned_abs())
}

/// A mate or a table's result, of either sign: past every evaluation.
#[must_use]
pub fn is_decided(score: i32) -> bool {
    score.unsigned_abs() >= u32::from(DECIDED_BOUND.unsigned_abs())
}

/// Why the position before the move at `ply` is left out, `None` where it may train. `score` is
/// the one a mate is read from, `None` where the move was not searched.
#[must_use]
pub fn dropped(ply: usize, in_check: bool, noisy: bool, score: Option<i32>) -> Option<Dropped> {
    if !(FIRST_PLY..=LAST_PLY).contains(&ply) {
        Some(Dropped::Outside)
    } else if in_check {
        Some(Dropped::InCheck)
    } else if noisy {
        Some(Dropped::Noisy)
    } else {
        match score {
            None => Some(Dropped::NoScore),
            Some(s) if is_decided(s) => Some(Dropped::Decided),
            Some(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Dropped, PLY_BANDS, dropped, is_mate, ply_band};
    use crate::constants::{DECIDED_BOUND, FIRST_PLY, LAST_PLY, MATE_BOUND};

    #[test]
    fn the_first_reason_in_order_is_the_one_given() {
        let all = |ply| dropped(ply, true, true, None);
        assert_eq!(all(FIRST_PLY - 1), Some(Dropped::Outside));
        assert_eq!(all(LAST_PLY + 1), Some(Dropped::Outside));
        assert_eq!(all(FIRST_PLY), Some(Dropped::InCheck));
        assert_eq!(dropped(LAST_PLY, false, true, None), Some(Dropped::Noisy));
        assert_eq!(
            dropped(LAST_PLY, false, false, None),
            Some(Dropped::NoScore)
        );
        let bound = i32::from(MATE_BOUND);
        assert_eq!(
            dropped(FIRST_PLY, false, false, Some(-bound)),
            Some(Dropped::Decided)
        );
        let decided = i32::from(DECIDED_BOUND);
        for s in [decided, -decided, bound - 1, 1 - bound] {
            assert_eq!(
                dropped(FIRST_PLY, false, false, Some(s)),
                Some(Dropped::Decided)
            );
        }
        for s in [decided - 1, 1 - decided] {
            assert_eq!(dropped(FIRST_PLY, false, false, Some(s)), None);
        }
        assert!(is_mate(bound) && is_mate(-bound) && !is_mate(1 - bound));
    }

    #[test]
    fn the_last_band_holds_every_ply_past_it() {
        assert_eq!(ply_band(0), 0);
        assert_eq!(ply_band(10), 1);
        assert_eq!(ply_band(10_000), PLY_BANDS - 1);
    }
}
