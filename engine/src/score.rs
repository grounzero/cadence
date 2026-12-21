// SPDX-License-Identifier: GPL-3.0-or-later

//! One type for every score the engine computes or prints.

use cadence_core::MAX_PLY;

/// From the side to move's point of view; a mate is `MATE - ply` for the side delivering it,
/// negated for the side receiving it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Score(i32);

/// The other side's view of the same score.
impl core::ops::Neg for Score {
    type Output = Score;

    #[inline]
    fn neg(self) -> Score {
        Score(-self.0)
    }
}

/// The number alone, as `cp` reports it.
impl core::fmt::Display for Score {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.0.fmt(f)
    }
}

/// Never a value the search returns.
pub const INFINITE: Score = Score(32_001);

/// A shorter mate scores higher, so the root prefers it.
pub const MATE: Score = Score(32_000);

/// `MAX_PLY` is 256 and checked, so the `as` cannot wrap.
#[expect(clippy::cast_possible_wrap, reason = "MAX_PLY is 256; asserted below")]
const MAX_PLY_SCORE: i32 = MAX_PLY as i32;
const _: () = assert!(MAX_PLY_SCORE as usize == MAX_PLY);

/// `ply` as a count of points. Every ply the search hands in is at most `MAX_PLY`.
#[inline]
#[expect(clippy::cast_possible_wrap, reason = "ply <= MAX_PLY, asserted")]
const fn ply_score(ply: usize) -> i32 {
    assert!(ply <= MAX_PLY);
    ply as i32
}

/// At or above this in magnitude is a mate; below is an evaluation.
pub const MATE_IN_MAX_PLY: Score = Score(MATE.0 - MAX_PLY_SCORE);

/// Evaluations lie strictly inside `(-MAX_EVAL, MAX_EVAL)`, below `MATE_IN_MAX_PLY`, so neither
/// scale can be mistaken for the other.
pub const MAX_EVAL: Score = Score(30_000);
const _: () = assert!(MAX_EVAL.0 < MATE_IN_MAX_PLY.0);

/// A tablebase win at ply `p` scores `TB_WIN - p`, so every found mate outranks every tablebase
/// win.
pub const TB_WIN: Score = Score(MATE_IN_MAX_PLY.0 - 1);

/// At or above this in magnitude a score is decided, by a mate or a table; below is an evaluation.
pub const TB_WIN_IN_MAX_PLY: Score = Score(TB_WIN.0 - MAX_PLY_SCORE);
const _: () = assert!(MAX_EVAL.0 < TB_WIN_IN_MAX_PLY.0);

/// A drawn position's score, at every draw rule.
pub const DRAW: Score = Score(0);

/// What a stopped search returns, outside every score's range so no reader can take it for one.
/// Only the stop's own path carries it, and a debug build refuses it anywhere a score is classified.
pub const ABORTED: Score = Score(INFINITE.0 + 1);

/// Whether `score` is a score at all, as `ABORTED` and its negation are not.
#[inline]
#[must_use]
const fn is_real(score: Score) -> bool {
    score.0 <= INFINITE.0 && score.0 >= -INFINITE.0
}

/// # Panics
///
/// If `ply` exceeds `MAX_PLY`.
#[inline]
#[must_use]
pub const fn mated_in(ply: usize) -> Score {
    Score(-MATE.0 + ply_score(ply))
}

/// # Panics
///
/// If `ply` exceeds `MAX_PLY`.
#[inline]
#[must_use]
pub const fn mate_in(ply: usize) -> Score {
    Score(MATE.0 - ply_score(ply))
}

/// # Panics
///
/// If `ply` exceeds `MAX_PLY`.
#[inline]
#[must_use]
pub const fn tb_win_in(ply: usize) -> Score {
    Score(TB_WIN.0 - ply_score(ply))
}

/// # Panics
///
/// If `ply` exceeds `MAX_PLY`.
#[inline]
#[must_use]
pub const fn tb_loss_in(ply: usize) -> Score {
    Score(-TB_WIN.0 + ply_score(ply))
}

#[inline]
#[must_use]
pub const fn is_mate(score: Score) -> bool {
    debug_assert!(is_real(score), "not a score: a stopped search's marker");
    score.0 >= MATE_IN_MAX_PLY.0 || score.0 <= -MATE_IN_MAX_PLY.0
}

/// A mate or a tablebase result: off the evaluation's scale, so no margin or learner may read it as
/// one.
#[inline]
#[must_use]
pub const fn is_decisive(score: Score) -> bool {
    debug_assert!(is_real(score), "not a score: a stopped search's marker");
    score.0 >= TB_WIN_IN_MAX_PLY.0 || score.0 <= -TB_WIN_IN_MAX_PLY.0
}

/// Mate in moves, positive when the side to move mates: `mate 1` is mate next move, `mate -1` being
/// mated next move.
#[must_use]
pub fn uci(score: Score) -> String {
    if is_mate(score) {
        let plies = MATE.0 - score.0.abs();
        // Rounding up: the mating move is ply 1 and move 1, and ply 2's mate is still mate 1 for
        // the side that delivered it.
        let moves = (plies + 1) / 2;
        if score.0 > 0 {
            format!("mate {moves}")
        } else {
            format!("mate -{moves}")
        }
    } else {
        format!("cp {score}")
    }
}

// ---------------------------------------------------------------------------
// The transposition table's scale
// ---------------------------------------------------------------------------

/// Elsewhere a mate or a tablebase result counts from the root, so one result has a different
/// number at every ply; the table stores it relative to the node.
///
/// # Panics
///
/// If `ply` exceeds `MAX_PLY`.
#[inline]
#[must_use]
#[expect(clippy::cast_possible_truncation, reason = "asserted in range below")]
pub const fn to_tt(score: Score, ply: usize) -> i16 {
    debug_assert!(is_real(score), "not a score: a stopped search's marker");
    let stored = if score.0 >= TB_WIN_IN_MAX_PLY.0 {
        score.0 + ply_score(ply)
    } else if score.0 <= -TB_WIN_IN_MAX_PLY.0 {
        score.0 - ply_score(ply)
    } else {
        score.0
    };
    // Adding `ply` back to a decided score cannot leave the range, and an evaluation is bounded by
    // `MAX_EVAL`, so neither reaches `i16`'s ends.
    debug_assert!(stored >= i16::MIN as i32 && stored <= i16::MAX as i32);
    stored as i16
}

/// The inverse of [`to_tt`] at the reading ply.
///
/// # Panics
///
/// If `ply` exceeds `MAX_PLY`.
#[inline]
#[must_use]
pub const fn from_tt(stored: i16, ply: usize) -> Score {
    let score = stored as i32;
    if score >= TB_WIN_IN_MAX_PLY.0 {
        Score(score - ply_score(ply))
    } else if score <= -TB_WIN_IN_MAX_PLY.0 {
        Score(score + ply_score(ply))
    } else {
        Score(score)
    }
}

// ---------------------------------------------------------------------------
// Windows, margins and differences
// ---------------------------------------------------------------------------

/// The next score up, which closes a null window over `score`.
#[inline]
#[must_use]
pub const fn above(score: Score) -> Score {
    Score(score.0 + 1)
}

/// The next score down.
#[inline]
#[must_use]
pub const fn below(score: Score) -> Score {
    Score(score.0 - 1)
}

/// Whether no score lies strictly between the two bounds.
#[inline]
#[must_use]
pub const fn is_null_window(alpha: Score, beta: Score) -> bool {
    beta.0 == alpha.0 + 1
}

/// Halfway from `alpha` up to `beta`, rounded toward `alpha`.
#[inline]
#[must_use]
pub const fn midway(alpha: Score, beta: Score) -> Score {
    Score(alpha.0 + (beta.0 - alpha.0) / 2)
}

/// `score` moved up by a margin in centipawns. It stops at the integer's end and never wraps.
#[inline]
#[must_use]
pub const fn raised_by(score: Score, margin: i32) -> Score {
    Score(score.0.saturating_add(margin))
}

/// `score` moved down by a margin in centipawns. It stops at the integer's end and never wraps.
#[inline]
#[must_use]
pub const fn lowered_by(score: Score, margin: i32) -> Score {
    Score(score.0.saturating_sub(margin))
}

/// A pruning margin added to `score`, or nothing where `score` is decided: a mate or a table's
/// result is not on the scale a margin is measured in.
#[inline]
#[must_use]
pub const fn margin_above(score: Score, margin: i32) -> Option<Score> {
    if is_decisive(score) {
        None
    } else {
        Some(raised_by(score, margin))
    }
}

/// A pruning margin taken from `score`, or nothing where `score` is decided, for
/// [`margin_above`]'s reason.
#[inline]
#[must_use]
pub const fn margin_below(score: Score, margin: i32) -> Option<Score> {
    if is_decisive(score) {
        None
    } else {
        Some(lowered_by(score, margin))
    }
}

/// An evaluation with its correction added. Both are bounded far inside the integer, so the sum is
/// plain.
#[inline]
#[must_use]
pub const fn corrected_by(eval: Score, correction: i32) -> Score {
    Score(eval.0 + correction)
}

/// How far `score` stands above `other`. It is centipawns only where both are evaluations.
#[inline]
#[must_use]
pub const fn gap(score: Score, other: Score) -> i32 {
    score.0 - other.0
}

/// A loss for the side to move by a mate or a table, at any ply.
#[inline]
#[must_use]
pub const fn is_decided_loss(score: Score) -> bool {
    score.0 <= -TB_WIN_IN_MAX_PLY.0
}

/// `raw` held strictly inside the evaluation's range.
#[inline]
#[must_use]
pub fn evaluation(raw: i32) -> Score {
    Score(raw.clamp(-MAX_EVAL.0 + 1, MAX_EVAL.0 - 1))
}

/// At or over the evaluation's upper edge, so no evaluation.
#[inline]
#[must_use]
pub const fn is_above_evaluations(score: Score) -> bool {
    score.0 >= MAX_EVAL.0
}

/// At or under the evaluation's lower edge, so no evaluation.
#[inline]
#[must_use]
pub const fn is_below_evaluations(score: Score) -> bool {
    score.0 <= -MAX_EVAL.0
}

/// The number itself, for a rule that has ruled out the scales it cannot read, or that prints it.
#[inline]
#[must_use]
pub const fn value(score: Score) -> i32 {
    score.0
}

/// A static evaluation read back from the table's sixteen bits.
#[inline]
#[must_use]
pub const fn eval_from_table(stored: i16) -> Score {
    Score(stored as i32)
}

/// A score of `points`, for a test to hand the search or to compare a result with. Only a test
/// build has it, so a score in play comes from the functions above and from nowhere else.
#[cfg(any(test, feature = "counters"))]
#[inline]
#[must_use]
pub const fn points(points: i32) -> Score {
    Score(points)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bounds, both edges of every range and plain evaluations, on each side of zero.
    fn samples() -> Vec<Score> {
        let positive = [
            Score(0),
            Score(1),
            Score(137),
            below(MAX_EVAL),
            MAX_EVAL,
            below(TB_WIN_IN_MAX_PLY),
            TB_WIN_IN_MAX_PLY,
            TB_WIN,
            MATE_IN_MAX_PLY,
            MATE,
        ];
        positive.iter().flat_map(|&s| [s, -s]).collect()
    }

    #[test]
    fn a_null_window_holds_no_score_between_its_bounds() {
        for alpha in samples() {
            assert!(is_null_window(alpha, above(alpha)), "{alpha}");
            assert!(!is_null_window(alpha, above(above(alpha))), "{alpha}");
            assert!(!is_null_window(alpha, alpha), "{alpha}");
            assert_eq!(below(above(alpha)), alpha);
            assert!(below(alpha) < alpha && alpha < above(alpha), "{alpha}");
        }
    }

    #[test]
    fn midway_is_inside_the_window_and_at_alpha_in_a_null_one() {
        for alpha in samples() {
            assert_eq!(midway(alpha, above(alpha)), alpha);
            for beta in samples().into_iter().filter(|&b| b > alpha) {
                let middle = midway(alpha, beta);
                assert!(alpha <= middle && middle < beta, "{alpha} {beta}");
                assert!(gap(middle, alpha) <= gap(beta, middle), "{alpha} {beta}");
            }
        }
    }

    #[test]
    fn a_margin_moves_a_score_and_never_wraps() {
        for score in samples() {
            assert_eq!(raised_by(score, 50), Score(score.0 + 50));
            assert_eq!(lowered_by(score, 50), Score(score.0 - 50));
            assert_eq!(raised_by(score, -50), lowered_by(score, 50));
            assert_eq!(gap(raised_by(score, 50), score), 50);
        }
        assert_eq!(raised_by(INFINITE, i32::MAX), Score(i32::MAX));
        assert_eq!(lowered_by(-INFINITE, i32::MAX), Score(i32::MIN));
    }

    #[test]
    fn a_corrected_evaluation_is_the_sum() {
        for correction in [-256, -1, 0, 1, 256] {
            for eval in [
                above(-MAX_EVAL),
                Score(-40),
                Score(0),
                Score(40),
                below(MAX_EVAL),
            ] {
                assert_eq!(corrected_by(eval, correction), raised_by(eval, correction));
            }
        }
    }

    #[test]
    fn a_decided_loss_is_a_mate_or_a_table_against_the_side_to_move() {
        for ply in [0, 1, 40, MAX_PLY] {
            assert!(is_decided_loss(mated_in(ply)), "mated in {ply}");
            assert!(is_decided_loss(tb_loss_in(ply)), "a table loss at {ply}");
            assert!(!is_decided_loss(mate_in(ply)), "mate in {ply}");
            assert!(!is_decided_loss(tb_win_in(ply)), "a table win at {ply}");
        }
        for score in samples() {
            assert_eq!(
                is_decided_loss(score),
                is_decisive(score) && score < DRAW,
                "{score}"
            );
        }
    }

    #[test]
    fn an_evaluation_is_strictly_inside_its_range() {
        assert_eq!(evaluation(i32::MAX), below(MAX_EVAL));
        assert_eq!(evaluation(i32::MIN), above(-MAX_EVAL));
        for raw in samples() {
            let eval = evaluation(raw.0);
            assert!(!is_above_evaluations(eval), "{raw}");
            assert!(!is_below_evaluations(eval), "{raw}");
            assert!(!is_decisive(eval), "{raw}");
            if !is_above_evaluations(raw) && !is_below_evaluations(raw) {
                assert_eq!(eval, raw);
            }
        }
    }

    #[test]
    fn every_decided_score_is_outside_the_evaluations() {
        assert!(is_above_evaluations(MAX_EVAL));
        assert!(!is_above_evaluations(below(MAX_EVAL)));
        assert!(is_below_evaluations(-MAX_EVAL));
        assert!(!is_below_evaluations(above(-MAX_EVAL)));
        for score in samples().into_iter().filter(|&s| is_decisive(s)) {
            assert_ne!(
                is_above_evaluations(score),
                is_below_evaluations(score),
                "{score}"
            );
        }
    }

    #[test]
    fn a_stored_evaluation_reads_back_as_its_number() {
        for stored in [i16::MIN, -29_999, -1, 0, 1, 29_999, i16::MAX] {
            assert_eq!(value(eval_from_table(stored)), i32::from(stored));
        }
    }
}

/// Any integer, so a proof that takes a score takes every one the field can hold.
#[cfg(kani)]
impl kani::Arbitrary for Score {
    fn any() -> Score {
        Score(kani::any())
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    /// A margin refuses exactly the decided scores, and on any other moves the score as the plain
    /// offset does.
    #[kani::proof]
    fn a_margin_refuses_exactly_the_decided_scores() {
        let score: Score = kani::any();
        kani::assume((-INFINITE..=INFINITE).contains(&score));
        let margin: i32 = kani::any();
        assert_eq!(margin_above(score, margin).is_none(), is_decisive(score));
        assert_eq!(margin_below(score, margin).is_none(), is_decisive(score));
        if !is_decisive(score) {
            assert_eq!(margin_above(score, margin), Some(raised_by(score, margin)));
            assert_eq!(margin_below(score, margin), Some(lowered_by(score, margin)));
        }
    }

    /// A stored score that reads as decided at any ply was decided as written, which a probe's
    /// refusal of decided scores rests on.
    #[kani::proof]
    fn a_score_decided_at_any_ply_was_decided_as_written() {
        let stored: i16 = kani::any();
        kani::assume((-INFINITE.0..=INFINITE.0).contains(&i32::from(stored)));
        let ply: usize = kani::any();
        kani::assume(ply <= MAX_PLY);
        if is_decisive(from_tt(stored, ply)) {
            assert!(is_decisive(from_tt(stored, 0)));
        }
    }

    /// `from_tt` inverts `to_tt` at every ply, and every stored value fits in an `i16`.
    #[kani::proof]
    fn the_table_scale_round_trips() {
        let score: Score = kani::any();
        kani::assume((-INFINITE..=INFINITE).contains(&score));
        let ply: usize = kani::any();
        kani::assume(ply <= MAX_PLY);
        assert_eq!(from_tt(to_tt(score, ply), ply), score);
    }

    /// Mate and tablebase scores are decisive at every ply, and no evaluation inside `MAX_EVAL` is.
    #[kani::proof]
    fn the_scales_do_not_overlap() {
        let ply: usize = kani::any();
        kani::assume(ply <= MAX_PLY);
        assert!(is_mate(mate_in(ply)) && is_mate(mated_in(ply)));
        assert!(is_decisive(tb_win_in(ply)) && !is_mate(tb_win_in(ply)));
        assert!(is_decisive(tb_loss_in(ply)) && !is_mate(tb_loss_in(ply)));
        let eval: Score = kani::any();
        kani::assume(eval > -MAX_EVAL && eval < MAX_EVAL);
        assert!(!is_decisive(eval));
    }
}
