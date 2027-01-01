// SPDX-License-Identifier: GPL-3.0-or-later

//! Rules that skip a move, or a whole node, on a static judgement. Nothing checks them afterwards;
//! the reductions in `depth` are different, because a second search can undo them.

use cadence_core::position::Board;
use cadence_core::{Move, PieceType};

use super::Search;
use super::depth::{REDUCTION_INDEX, line_plies};
use crate::score::{self, Score};
use crate::static_exchange;
use crate::transposition_table::Bound;
use crate::tune::{MILLI, Tunable, Tunables};

/// An earlier search, at whatever depth, found that this position scores below beta. Passing the
/// move is then unlikely to do better, so the null move is not worth trying.
#[must_use]
pub fn pass_refused(stored: Option<(Score, Bound)>, beta: Score) -> bool {
    stored
        .is_some_and(|(score, bound)| matches!(bound, Bound::Upper | Bound::Exact) && score < beta)
}

/// With only king and pawns, the side to move is sometimes better off passing. A good score after a
/// pass then proves nothing, so the null move is not tried.
#[must_use]
pub fn has_non_pawn_material(board: &Board) -> bool {
    let us = board.side_to_move();
    (board.by_colour(us) & !(board.by_type(PieceType::Pawn) | board.by_type(PieceType::King))).any()
}

/// Safe for any tuned value: nothing overflows, and a multiplier of zero gives [`REDUCTION_INDEX`]
/// instead of dividing by zero.
#[must_use]
pub fn lmp_count(tunables: &Tunables, depth: u32) -> usize {
    let multiplier = u64::try_from(tunables.get(Tunable::LmpMultiplier)).unwrap_or(0);
    let scaled = u64::from(depth)
        .saturating_mul(u64::from(depth))
        .saturating_mul(multiplier);
    let counted = scaled / u64::from(MILLI.unsigned_abs());
    REDUCTION_INDEX.saturating_add(usize::try_from(counted).unwrap_or(usize::MAX))
}

/// Not used in check or when alpha is a decided loss, where a skipped move may be the only defence
/// to a mate, nor at a PV node, whose line is reported. Nothing searches a skipped move again.
#[must_use]
pub fn lmp_index(
    tunables: &Tunables,
    in_check: bool,
    pv: bool,
    depth: u32,
    moves: usize,
    alpha: Score,
) -> Option<usize> {
    let count = lmp_count(tunables, depth);
    let deepest = tunables.unsigned(Tunable::LmpDepth);
    let lost = alpha <= -score::TB_WIN_IN_MAX_PLY;
    (!in_check && !pv && !lost && depth <= deepest && moves > count).then_some(count)
}

/// Worked out once for the node, because each of its moves asks for it.
pub(super) struct SkipGate {
    /// False one half-move before the fifty-move draw. Every quiet move but a pawn's then draws, so
    /// a rule that goes by a static score would be judging the wrong thing.
    pub(super) clock_open: bool,
    pub(super) futile: bool,
    pub(super) late_from: Option<usize>,
    pub(super) loss_allowed: Option<i32>,
    pub(super) killers: [Move; 2],
}

/// The check exemption is the caller's.
#[must_use]
pub fn lmp_skips(from: Option<usize>, m: Move, killers: [Move; 2], index: usize) -> bool {
    from.is_some_and(|count| index >= count) && !m.is_noisy() && m != killers[0] && m != killers[1]
}

#[must_use]
pub fn futility_margin(tunables: &Tunables, depth: u32) -> i32 {
    // Saturating, so that no depth can make it overflow.
    let per_ply = tunables.get(Tunable::FutilityMargin);
    per_ply.saturating_mul(i32::try_from(depth).unwrap_or(i32::MAX))
}

/// A margin can be added to this without a check only because [`margin_eval`] keeps mate and
/// tablebase scores out. Debug builds make sure that it did.
#[inline]
fn evaluation(eval: Score) -> Score {
    debug_assert!(
        !score::is_decisive(eval),
        "a decided score where an evaluation belongs"
    );
    eval
}

/// Never in check, where `eval` is `None`, and never when alpha is a mate or tablebase score,
/// beside which a margin means nothing.
#[must_use]
pub fn futile_node(tunables: &Tunables, eval: Option<Score>, depth: u32, alpha: Score) -> bool {
    let Some(eval) = eval else {
        return false;
    };
    depth <= tunables.unsigned(Tunable::FutilityDepth)
        && !score::is_decisive(alpha)
        && score::raised_by(evaluation(eval), futility_margin(tunables, depth)) <= alpha
}

/// A stored score is a better guess than the static evaluation when its bound shows the evaluation
/// to be too low or too high. Mate and tablebase scores are left out, because a margin means
/// nothing beside one.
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

const LOSS_PER_PLY: i32 = 300;

const LOSS_DEPTH: u32 = 2;

#[must_use]
pub fn loss_allowed(in_check: bool, pv: bool, depth: u32, alpha: Score) -> Option<i32> {
    let acts = !in_check && !pv && depth <= LOSS_DEPTH && !score::is_decisive(alpha);
    acts.then_some(LOSS_PER_PLY.saturating_mul(depth.cast_signed()))
}

#[must_use]
pub fn reverse_futility_margin(tunables: &Tunables, depth: u32) -> i32 {
    // Saturating, for the same reason as [`futility_margin`].
    let per_ply = tunables.get(Tunable::ReverseFutilityMargin);
    per_ply.saturating_mul(i32::try_from(depth).unwrap_or(i32::MAX))
}

/// Returns `beta` and not the evaluation, because no search has checked the evaluation here and a
/// higher score would mislead the nodes above.
#[must_use]
pub fn reverse_futile(
    tunables: &Tunables,
    eval: Option<Score>,
    depth: u32,
    beta: Score,
) -> Option<Score> {
    let bound = score::lowered_by(evaluation(eval?), reverse_futility_margin(tunables, depth));
    (!score::is_decisive(beta) && bound >= beta).then_some(beta)
}

/// Never in check, where `eval` is `None`.
#[must_use]
pub fn probcut_bound(
    tunables: &Tunables,
    eval: Option<Score>,
    depth: u32,
    alpha: Score,
    beta: Score,
) -> Option<Score> {
    eval?;
    // This already gives `None` when `beta` is a mate or tablebase score, so only the raised target
    // is checked below.
    let raised = score::margin_above(beta, tunables.get(Tunable::ProbcutMargin))?;
    (depth >= tunables.unsigned(Tunable::ProbcutDepth)
        && score::is_null_window(alpha, beta)
        && !score::is_decisive(raised))
    .then_some(raised)
}

/// At zero the quiescence search takes over.
#[must_use]
pub fn probcut_depth(tunables: &Tunables, depth: u32) -> u32 {
    depth.saturating_sub(tunables.unsigned(Tunable::ProbcutReduction))
}

impl<S: crate::search::Settings> Search<'_, S> {
    /// Every rule that skips a move must be asked here and nowhere else, so that none can miss the
    /// two checks that come first.
    #[allow(
        clippy::too_many_arguments,
        reason = "the last four are facts about the move that only the loop has"
    )]
    pub(super) fn skips(
        &mut self,
        board: &Board,
        gate: &SkipGate,
        best: Score,
        m: Move,
        index: usize,
        quiet_index: usize,
        lost: bool,
    ) -> bool {
        // While every move so far loses by force, nothing is skipped. The node would otherwise
        // return that loss without having tried the moves that might avoid it.
        if !gate.clock_open || best <= -score::TB_WIN_IN_MAX_PLY {
            return false;
        }
        // Two rules can skip the same move, and their order changes only which counter goes up.
        self.futile(board, gate.futile, m, index)
            || self.given_up(board, gate.late_from, m, gate.killers, quiet_index)
            || self.loses_more(board, gate.loss_allowed, m, lost)
    }

    /// Whether the move gives check is asked last: it is slow to work out, and only a move about to
    /// be skipped needs it.
    fn futile(&mut self, board: &Board, futile: bool, m: Move, index: usize) -> bool {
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

    /// Whether the move gives check is asked last, as in [`Search::futile`].
    fn given_up(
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

    fn loses_more(&mut self, board: &Board, allowed: Option<i32>, m: Move, lost: bool) -> bool {
        let Some(allowed) = allowed.filter(|_| lost && m.is_capture()) else {
            return false;
        };
        self.stats.loss_exchanges.add_one();
        if static_exchange::see_ge(board, m, -allowed) || board.gives_check(m) {
            return false;
        }
        self.stats.losing_captures_skipped.add_one();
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
        // Near the fifty-move draw a good evaluation may still end in a draw, so it must not end
        // the node.
        if u32::from(board.halfmove_clock()) + line_plies(depth) >= 100 {
            return None;
        }
        if !score::is_null_window(alpha, beta) {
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

    #[kani::proof]
    #[kani::unwind(24)]
    fn no_margin_fires_on_a_decided_bound() {
        let tunables = Tunables::any();
        let (eval, depth): (Option<Score>, u32) = (kani::any(), kani::any());
        let (alpha, beta): (Score, Score) = (kani::any(), kani::any());
        let scores = -score::INFINITE..=score::INFINITE;
        kani::assume(scores.contains(&alpha) && scores.contains(&beta));
        // What [`margin_eval`] can return: never a mate or tablebase score.
        kani::assume(eval.is_none_or(|e| scores.contains(&e) && !score::is_decisive(e)));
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

    #[kani::proof]
    #[kani::unwind(24)]
    fn late_move_pruning_keeps_its_exemptions() {
        let tunables = Tunables::any();
        let (in_check, pv) = (kani::any(), kani::any());
        let (depth, moves): (u32, usize) = (kani::any(), kani::any());
        let alpha: Score = kani::any();
        kani::assume((-score::INFINITE..=score::INFINITE).contains(&alpha));
        assert!(lmp_count(&tunables, depth) >= REDUCTION_INDEX);
        if let Some(count) = lmp_index(&tunables, in_check, pv, depth, moves, alpha) {
            assert!(!in_check && !pv && alpha > -score::TB_WIN_IN_MAX_PLY);
            assert!(count >= REDUCTION_INDEX && moves > count);
        }
    }
}
