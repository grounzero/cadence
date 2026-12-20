// SPDX-License-Identifier: GPL-3.0-or-later

//! The positions every reader of a game leaves out, and the ply bands it counts them by, so the
//! writer's extraction and the converter cannot count them differently.

use crate::chunk::NO_SCORE;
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

/// The longest run among a game's last `window` labels that each show one side ahead by `win` or
/// more in White's view, a mate past any bound and a move with no score breaking it. `white_first`
/// says who makes the first of `moves`, each labelled from its mover's side.
#[must_use]
pub fn longest_won_run(moves: &[(u16, i16)], white_first: bool, win: i16, window: usize) -> usize {
    let from = moves.len().saturating_sub(window);
    let (mut leader, mut run, mut longest) = (None, 0, 0);
    for (ply, &(_, score)) in moves.iter().enumerate().skip(from) {
        let for_white = if (ply % 2 == 0) == white_first {
            i32::from(score)
        } else {
            -i32::from(score)
        };
        let ahead = if score == NO_SCORE {
            None
        } else if for_white >= i32::from(win) {
            Some(true)
        } else if for_white <= -i32::from(win) {
            Some(false)
        } else {
            None
        };
        run = if ahead.is_some() && ahead == leader {
            run + 1
        } else {
            usize::from(ahead.is_some())
        };
        leader = ahead;
        longest = longest.max(run);
    }
    longest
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
    use super::{Dropped, PLY_BANDS, dropped, is_mate, longest_won_run, ply_band};
    use crate::chunk::NO_SCORE;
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

    /// Each label is its mover's, so a side ahead reads with alternating signs: White moves at even
    /// plies when it moves first.
    #[test]
    fn a_won_run_is_the_longest_stretch_of_one_side_ahead_in_the_window() {
        let run = |scores: &[i16], white_first: bool, window: usize| {
            let moves: Vec<(u16, i16)> = scores.iter().map(|&s| (0, s)).collect();
            longest_won_run(&moves, white_first, 1_000, window)
        };
        assert_eq!(run(&[0, 0, 1_000, -1_200, 1_500, -1_000], true, 6), 4);
        assert_eq!(run(&[0, 0, 1_000, -1_200, 1_500, -1_000], false, 6), 4);
        assert_eq!(run(&[1_500, -1_500, 1_500, 0, 0, 0], true, 6), 3);
        assert_eq!(run(&[1_500, -1_500, 1_500, 0, 0, 0], true, 3), 0);
        assert_eq!(run(&[1_500, -1_500, -1_500, 1_500, -1_500], true, 5), 3);
        assert_eq!(run(&[1_500; 6], true, 6), 1);
        assert_eq!(
            run(&[1_500, -1_500, NO_SCORE, -1_500, 1_500, -1_500], true, 6),
            3
        );
        assert_eq!(run(&[999, -1_000], true, 100), 1);
        assert_eq!(run(&[MATE_BOUND, -MATE_BOUND], true, 100), 2);
        assert_eq!(run(&[], true, 100), 0);
    }

    #[test]
    fn the_last_band_holds_every_ply_past_it() {
        assert_eq!(ply_band(0), 0);
        assert_eq!(ply_band(10), 1);
        assert_eq!(ply_band(10_000), PLY_BANDS - 1);
    }
}
