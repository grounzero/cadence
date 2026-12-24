// SPDX-License-Identifier: GPL-3.0-or-later

//! The scale of every score. Evaluations are in the middle, tablebase results outside them and
//! mates outside those, and the ranges never overlap, so a score's number alone says which kind it
//! is.

use cadence_core::MAX_PLY;

/// From the side to move's point of view. A mate is `MATE` less its distance from the root in plies
/// for the side giving it, and the negative of that for the side being mated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Score(i32);

/// The same score from the other side's point of view.
impl core::ops::Neg for Score {
    type Output = Score;

    #[inline]
    fn neg(self) -> Score {
        Score(-self.0)
    }
}

/// Prints the plain number, so a score that may be a mate must be printed with [`uci`].
impl core::fmt::Display for Score {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.0.fmt(f)
    }
}

/// Beyond every real score, for a window that is open at one end. The search never returns it.
pub const INFINITE: Score = Score(32_001);

/// A mate `n` plies from the root scores `MATE - n`, so that a quicker mate scores higher and is
/// preferred.
pub const MATE: Score = Score(32_000);

#[expect(clippy::cast_possible_wrap, reason = "MAX_PLY is 256; asserted below")]
const MAX_PLY_SCORE: i32 = MAX_PLY as i32;
const _: () = assert!(MAX_PLY_SCORE as usize == MAX_PLY);

/// The search never passes a `ply` above `MAX_PLY`.
#[inline]
#[expect(clippy::cast_possible_wrap, reason = "ply <= MAX_PLY, asserted")]
const fn ply_score(ply: usize) -> i32 {
    assert!(ply <= MAX_PLY);
    ply as i32
}

/// A score is a mate when it is at least this far from zero.
pub const MATE_IN_MAX_PLY: Score = Score(MATE.0 - MAX_PLY_SCORE);

/// Every evaluation is strictly between `-MAX_EVAL` and `MAX_EVAL`. That is short of every
/// tablebase and mate score, so neither can be mistaken for an evaluation.
pub const MAX_EVAL: Score = Score(30_000);
const _: () = assert!(MAX_EVAL.0 < MATE_IN_MAX_PLY.0);

/// A tablebase win `p` plies from the root scores `TB_WIN - p`. It is below every mate, so a mate
/// the search has found is always preferred.
pub const TB_WIN: Score = Score(MATE_IN_MAX_PLY.0 - 1);

/// A score is decided, by a mate or by the tablebases, when it is at least this far from zero.
/// Anything nearer is an evaluation.
pub const TB_WIN_IN_MAX_PLY: Score = Score(TB_WIN.0 - MAX_PLY_SCORE);
const _: () = assert!(MAX_EVAL.0 < TB_WIN_IN_MAX_PLY.0);

pub const DRAW: Score = Score(0);

/// What a search returns once it has been stopped. It is outside the range of every real score, so
/// that a debug build catches code that treats it as one.
pub const ABORTED: Score = Score(INFINITE.0 + 1);

/// False for [`ABORTED`], whichever side it is seen from.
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

/// Whether the score is a mate or a tablebase result. Neither is measured in centipawns, so a rule
/// that adds a margin to a score or learns from its size must leave these out.
#[inline]
#[must_use]
pub const fn is_decisive(score: Score) -> bool {
    debug_assert!(is_real(score), "not a score: a stopped search's marker");
    score.0 >= TB_WIN_IN_MAX_PLY.0 || score.0 <= -TB_WIN_IN_MAX_PLY.0
}

/// UCI counts a mate in moves and not in plies. `mate 1` means the side to move mates on its next
/// move, and `mate -1` that it is mated on the opponent's.
#[must_use]
pub fn uci(score: Score) -> String {
    if is_mate(score) {
        let plies = MATE.0 - score.0.abs();
        // Rounded up, because the side to move plays the odd plies: its mate at ply 1 is move 1,
        // and at ply 3 it is move 2.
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

/// The search counts a mate or a tablebase result from the root, so the same one has a different
/// number at every ply. The table keeps it counted from the node, so that it is right wherever the
/// position is met again.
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
    // Adding `ply` takes a score to `INFINITE + MAX_PLY` at most, which fits in an `i16`.
    debug_assert!(stored >= i16::MIN as i32 && stored <= i16::MAX as i32);
    stored as i16
}

/// Undoes [`to_tt`]. `ply` is that of the node reading the score, which need not be that of the
/// node that stored it.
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

/// The next score up. A window from a score to this one is a null window, which has no score
/// between its bounds.
#[inline]
#[must_use]
pub const fn above(score: Score) -> Score {
    Score(score.0 + 1)
}

#[inline]
#[must_use]
pub const fn below(score: Score) -> Score {
    Score(score.0 - 1)
}

#[inline]
#[must_use]
pub const fn is_null_window(alpha: Score, beta: Score) -> bool {
    beta.0 == alpha.0 + 1
}

/// Rounded toward `alpha`, so that the result is always below `beta`.
#[inline]
#[must_use]
pub const fn midway(alpha: Score, beta: Score) -> Score {
    Score(alpha.0 + (beta.0 - alpha.0) / 2)
}

/// `margin` is in centipawns. The sum stops at the largest integer instead of wrapping round.
#[inline]
#[must_use]
pub const fn raised_by(score: Score, margin: i32) -> Score {
    Score(score.0.saturating_add(margin))
}

/// `margin` is in centipawns. The difference stops at the smallest integer instead of wrapping
/// round.
#[inline]
#[must_use]
pub const fn lowered_by(score: Score, margin: i32) -> Score {
    Score(score.0.saturating_sub(margin))
}

/// `None` for a mate or a tablebase result, because a margin in centipawns means nothing on that
/// scale.
#[inline]
#[must_use]
pub const fn margin_above(score: Score, margin: i32) -> Option<Score> {
    if is_decisive(score) {
        None
    } else {
        Some(raised_by(score, margin))
    }
}

/// `None` for a mate or a tablebase result, for the reason given at [`margin_above`].
#[inline]
#[must_use]
pub const fn margin_below(score: Score, margin: i32) -> Option<Score> {
    if is_decisive(score) {
        None
    } else {
        Some(lowered_by(score, margin))
    }
}

/// Both numbers are far too small for the sum to overflow.
#[inline]
#[must_use]
pub const fn corrected_by(eval: Score, correction: i32) -> Score {
    Score(eval.0 + correction)
}

/// How far `score` is above `other`. It is in centipawns only when both are evaluations.
#[inline]
#[must_use]
pub const fn gap(score: Score, other: Score) -> i32 {
    score.0 - other.0
}

/// Whether the side to move is mated or has lost by the tablebases, however far off the end is.
#[inline]
#[must_use]
pub const fn is_decided_loss(score: Score) -> bool {
    score.0 <= -TB_WIN_IN_MAX_PLY.0
}

/// Clamps `raw` so that no evaluation can be read as a mate or a tablebase result.
#[inline]
#[must_use]
pub fn evaluation(raw: i32) -> Score {
    Score(raw.clamp(-MAX_EVAL.0 + 1, MAX_EVAL.0 - 1))
}

/// Whether the score is too high to be an evaluation.
#[inline]
#[must_use]
pub const fn is_above_evaluations(score: Score) -> bool {
    score.0 >= MAX_EVAL.0
}

/// Whether the score is too low to be an evaluation.
#[inline]
#[must_use]
pub const fn is_below_evaluations(score: Score) -> bool {
    score.0 <= -MAX_EVAL.0
}

/// The plain number. A rule that calculates with it must first rule out mates and tablebase
/// results.
#[inline]
#[must_use]
pub const fn value(score: Score) -> i32 {
    score.0
}

/// Only for a static evaluation, which is stored as it is. A score from the search must be read
/// with [`from_tt`].
#[inline]
#[must_use]
pub const fn eval_from_table(stored: i16) -> Score {
    Score(stored as i32)
}

/// For tests only. The engine itself must make its scores with the functions above, so that each is
/// on the right scale.
#[cfg(any(test, feature = "counters"))]
#[inline]
#[must_use]
pub const fn points(points: i32) -> Score {
    Score(points)
}

#[cfg(test)]
mod tests {
    use super::*;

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

/// Any integer at all, so each proof must state the range it needs.
#[cfg(kani)]
impl kani::Arbitrary for Score {
    fn any() -> Score {
        Score(kani::any())
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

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

    /// The table's probe checks a score as it was stored, before working out its value at the
    /// reading ply. That is safe only because no ply can turn a stored evaluation into a mate or a
    /// tablebase result.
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

    /// This also proves that a stored score always fits in an `i16`, because `to_tt` asserts it.
    #[kani::proof]
    fn the_table_scale_round_trips() {
        let score: Score = kani::any();
        kani::assume((-INFINITE..=INFINITE).contains(&score));
        let ply: usize = kani::any();
        kani::assume(ply <= MAX_PLY);
        assert_eq!(from_tt(to_tt(score, ply), ply), score);
    }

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
