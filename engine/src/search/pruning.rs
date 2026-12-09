// SPDX-License-Identifier: GPL-3.0-or-later

//! A skipped move is never looked at again; reductions, which a re-search can undo, are in `depth`.

use cadence_core::position::Board;
use cadence_core::{Move, PieceType};

use super::Search;
use super::depth::REDUCTION_INDEX;
use crate::score::{self, Score};
use crate::see;
use crate::tt::Bound;
use crate::tune::{MILLI, Tunable, Tunables};

/// Whether the table refuses a pass: an entry whose score bounds the node from above below beta
/// says it scored under beta when last searched, at whatever depth, so a pass is unlikely to cut.
#[must_use]
pub fn pass_refused(stored: Option<(Score, Bound)>, beta: Score) -> bool {
    stored
        .is_some_and(|(score, bound)| matches!(bound, Bound::Upper | Bound::Exact) && score < beta)
}

/// The zugzwang guard: passing is what a side in zugzwang wants and may not have, so the null
/// move's evidence is inverted exactly there.
#[must_use]
pub fn has_non_pawn_material(board: &Board) -> bool {
    let us = board.side_to_move();
    (board.by_colour(us) & !(board.by_type(PieceType::Pawn) | board.by_type(PieceType::King))).any()
}

/// `false` where either reading is missing: an unknown is not known to be improving.
#[must_use]
pub fn improving(evals: &[Option<Score>], ply: usize) -> bool {
    let now = evals.get(ply).copied().flatten();
    let then = ply
        .checked_sub(2)
        .and_then(|p| evals.get(p))
        .copied()
        .flatten();
    match (now, then) {
        (Some(now), Some(then)) => now > then,
        _ => false,
    }
}

/// Total: the products saturate, and a multiplier of zero gives [`REDUCTION_INDEX`] rather than a
/// division by zero.
#[must_use]
pub fn lmp_count(tunables: &Tunables, depth: u32) -> usize {
    let multiplier = u64::try_from(tunables.get(Tunable::LmpMultiplier)).unwrap_or(0);
    let scaled = u64::from(depth)
        .saturating_mul(u64::from(depth))
        .saturating_mul(multiplier);
    let counted = scaled / u64::from(MILLI.unsigned_abs());
    REDUCTION_INDEX.saturating_add(usize::try_from(counted).unwrap_or(usize::MAX))
}

/// Refused in check, where a wrong skip loses a mate defence, and at PV nodes, whose line is the
/// one reported. Unlike a reduction, a skip is never re-searched.
#[must_use]
pub fn lmp_index(
    tunables: &Tunables,
    in_check: bool,
    pv: bool,
    depth: u32,
    moves: usize,
) -> Option<usize> {
    let count = lmp_count(tunables, depth);
    let deepest = tunables.unsigned(Tunable::LmpDepth);
    (!in_check && !pv && depth <= deepest && moves > count).then_some(count)
}

/// The check exemption is the caller's.
#[must_use]
pub fn lmp_skips(from: Option<usize>, m: Move, killers: [Move; 2], index: usize) -> bool {
    from.is_some_and(|count| index >= count) && !m.is_noisy() && m != killers[0] && m != killers[1]
}

#[must_use]
pub fn futility_margin(tunables: &Tunables, depth: u32) -> Score {
    // Saturating, so the function is total and a gate can pin it; [`futile_node`]'s saturating add
    // keeps the pair from overflowing at any depth.
    let per_ply = tunables.get(Tunable::FutilityMargin);
    per_ply.saturating_mul(Score::try_from(depth).unwrap_or(Score::MAX))
}

/// Alpha on the decided scale refuses it; in check `eval` is `None`, so it cannot fire.
#[must_use]
pub fn futile_node(tunables: &Tunables, eval: Option<Score>, depth: u32, alpha: Score) -> bool {
    let Some(eval) = eval else {
        return false;
    };
    depth <= tunables.unsigned(Tunable::FutilityDepth)
        && !score::is_decisive(alpha)
        && eval.saturating_add(futility_margin(tunables, depth)) <= alpha
}

/// The evaluation the margins read: the table's score where its bound says the static one is too
/// low or too high, unless it is decisive. Improving and the correction keep the static one.
#[must_use]
pub fn margin_eval(eval: Option<Score>, stored: Option<(Score, Bound)>) -> Option<Score> {
    let eval = eval?;
    let Some((value, bound)) = stored.filter(|&(value, _)| !score::is_decisive(value)) else {
        return Some(eval);
    };
    let agrees = match bound {
        Bound::Exact => true,
        Bound::Lower => value > eval,
        Bound::Upper => value < eval,
    };
    Some(if agrees { value } else { eval })
}

/// The check exemption is the caller's.
#[must_use]
pub fn futility_skips(futile: bool, m: Move, index: usize) -> bool {
    futile && index > 0 && !m.is_noisy()
}

/// The deepest node at which a quiet move is given up for the material its exchange loses.
pub const SEE_QUIET_DEPTH: u32 = 5;
/// Centipawns a quiet move's exchange may lose for each ply of depth and still be searched.
pub const SEE_QUIET_SCALE: i32 = 100;

/// The exchange a quiet move must reach to be searched, or `None` where none is asked: at a full
/// window, in check, or past [`SEE_QUIET_DEPTH`].
#[must_use]
pub fn see_quiet_threshold(in_check: bool, pv: bool, depth: u32) -> Option<i32> {
    if in_check || pv || depth > SEE_QUIET_DEPTH {
        return None;
    }
    let d = i32::try_from(depth).unwrap_or(i32::MAX);
    Some(SEE_QUIET_SCALE.saturating_mul(d).saturating_neg())
}

/// Whether a quiet move's exchange is read at all: a quiet move after the first, where a threshold
/// is asked.
fn see_quiet_reads(threshold: Option<i32>, m: Move, index: usize) -> bool {
    threshold.is_some() && index > 0 && !m.is_noisy()
}

/// The check exemption is the caller's, as in [`futility_skips`].
#[must_use]
pub fn see_quiet_skips(threshold: Option<i32>, board: &Board, m: Move, index: usize) -> bool {
    see_quiet_reads(threshold, m, index) && threshold.is_some_and(|t| !see::see_ge(board, m, t))
}

#[must_use]
pub fn reverse_futility_margin(tunables: &Tunables, depth: u32) -> Score {
    // Saturating, for [`futility_margin`]'s reason.
    let per_ply = tunables.get(Tunable::ReverseFutilityMargin);
    per_ply.saturating_mul(Score::try_from(depth).unwrap_or(Score::MAX))
}

/// Returns `beta`, not the evaluation: that is an unverified guess, and as a fail-soft score it
/// loosened every bound above it.
#[must_use]
pub fn reverse_futile(
    tunables: &Tunables,
    eval: Option<Score>,
    depth: u32,
    beta: Score,
) -> Option<Score> {
    let bound = eval?.saturating_sub(reverse_futility_margin(tunables, depth));
    (!score::is_decisive(beta) && bound >= beta).then_some(beta)
}

/// In check `eval` is `None`, so the rule never runs there.
#[must_use]
pub fn probcut_bound(
    tunables: &Tunables,
    eval: Option<Score>,
    depth: u32,
    alpha: Score,
    beta: Score,
) -> Option<Score> {
    eval?;
    let raised = beta.saturating_add(tunables.get(Tunable::ProbcutMargin));
    (depth >= tunables.unsigned(Tunable::ProbcutDepth)
        && beta == alpha + 1
        && !score::is_decisive(beta)
        && !score::is_decisive(raised))
    .then_some(raised)
}

/// What the probe's reduced search is given, floored at zero, where quiescence takes over.
#[must_use]
pub fn probcut_depth(tunables: &Tunables, depth: u32) -> u32 {
    depth.saturating_sub(tunables.unsigned(Tunable::ProbcutReduction))
}

impl<S: crate::search::Settings> Search<'_, S> {
    /// `gives_check` last: it is the only expensive question, and only a move about to be skipped
    /// has to answer it.
    pub(super) fn futile(&mut self, board: &Board, futile: bool, m: Move, index: usize) -> bool {
        if !futility_skips(futile, m, index) {
            return false;
        }
        if board.gives_check(m) {
            self.stats.futility_kept_check.add_one();
            return false;
        }
        self.stats.futility_skipped.add_one();
        true
    }

    /// `gives_check` last, as in [`Search::futile`].
    pub(super) fn given_up(
        &mut self,
        board: &Board,
        from: Option<usize>,
        m: Move,
        killers: [Move; 2],
        index: usize,
    ) -> bool {
        if !lmp_skips(from, m, killers, index) {
            return false;
        }
        if board.gives_check(m) {
            self.stats.lmp_kept_check.add_one();
            return false;
        }
        self.stats.lmp_skipped.add_one();
        true
    }

    /// `gives_check` last, as in [`Search::futile`].
    pub(super) fn exchange_lost(
        &mut self,
        board: &Board,
        threshold: Option<i32>,
        m: Move,
        index: usize,
    ) -> bool {
        if !see_quiet_reads(threshold, m, index) {
            return false;
        }
        self.stats.see_quiet_exchanges.add_one();
        if !see_quiet_skips(threshold, board, m, index) {
            return false;
        }
        if board.gives_check(m) {
            self.stats.see_quiet_kept_check.add_one();
            return false;
        }
        self.stats.see_quiet_skipped.add_one();
        true
    }

    pub(super) fn reverse_futility(
        &mut self,
        board: &Board,
        depth: u32,
        eval: Option<Score>,
        alpha: Score,
        beta: Score,
    ) -> Option<Score> {
        let bound = reverse_futile(&self.tunables, eval, depth, beta)?;
        if board.halfmove_clock() >= 100 {
            return None;
        }
        if beta != alpha + 1 {
            self.stats.reverse_futility_refused_window.add_one();
            return None;
        }
        self.stats.reverse_futility_cutoffs.add_one();
        Some(bound)
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;
    use crate::tune::PARAMS;

    fn tunables() -> Tunables {
        let mut tunables = Tunables::DEFAULT;
        for param in PARAMS {
            param.set(&mut tunables, kani::any());
        }
        tunables
    }

    /// No margin rule fires on a decided bound or in check, and none overflows near a mate.
    #[kani::proof]
    #[kani::unwind(22)]
    fn no_margin_fires_on_a_decided_bound() {
        let tunables = tunables();
        let (eval, depth): (Option<Score>, u32) = (kani::any(), kani::any());
        let (alpha, beta): (Score, Score) = (kani::any(), kani::any());
        let scores = -score::INFINITE..=score::INFINITE;
        kani::assume(scores.contains(&alpha) && scores.contains(&beta));
        kani::assume(eval.is_none_or(|e| scores.contains(&e)));
        if futile_node(&tunables, eval, depth, alpha) {
            assert!(eval.is_some() && !score::is_decisive(alpha));
        }
        if let Some(cut) = reverse_futile(&tunables, eval, depth, beta) {
            assert!(cut == beta && eval.is_some() && !score::is_decisive(beta));
        }
        if let Some(raised) = probcut_bound(&tunables, eval, depth, alpha, beta) {
            assert!(eval.is_some() && !score::is_decisive(beta) && !score::is_decisive(raised));
        }
    }

    /// Late move pruning gives up no move before `REDUCTION_INDEX`, nor in check, nor at a PV node.
    #[kani::proof]
    #[kani::unwind(22)]
    fn late_move_pruning_keeps_its_exemptions() {
        let tunables = tunables();
        let (in_check, pv) = (kani::any(), kani::any());
        let (depth, moves): (u32, usize) = (kani::any(), kani::any());
        assert!(lmp_count(&tunables, depth) >= REDUCTION_INDEX);
        if let Some(count) = lmp_index(&tunables, in_check, pv, depth, moves) {
            assert!(!in_check && !pv && count >= REDUCTION_INDEX && moves > count);
        }
    }
}
