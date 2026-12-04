// SPDX-License-Identifier: GPL-3.0-or-later

//! A diagnostic on its own branch: how often each untested search rule's condition holds, counted
//! where the rule would act. Nothing here is read on a decision path.

use cadence_core::position::Board;
use cadence_core::{MAX_PLY, Move, PieceType};

use crate::score::Score;

use super::counters::Counter;
use crate::see;

macro_rules! triggers {
    ($($name:ident),* $(,)?) => {
        /// One count per condition, in the order of [`NAMES`].
        #[derive(Clone, Copy)]
        #[repr(usize)]
        #[allow(dead_code, reason = "a diagnostic")]
        pub(super) enum T { $($name),* }

        /// The printed name of each count.
        pub const NAMES: &[&str] = &[$(stringify!($name)),*];
    };
}

triggers!(
    MainNodes,
    MainEvalNodes,
    QsNodes,
    LoopMoves,
    RfpEligible,
    RfpImproving,
    RfpImprovingFlip,
    RfpCutsDepth7,
    RfpCutsDepth9,
    LmrResearch,
    ResearchDeeper,
    ResearchShallower,
    LmrReduced,
    TtEvalRefine,
    TtEvalRefineFlipsRfp,
    TtEvalRefineFlipsFutility,
    NullUpperBelowBeta,
    NullUpperBelowBetaCut,
    SeeQuietCandidates,
    LmrExemptCheckOrKiller,
    ContCorrectionNodes,
    NullAttempts,
    NullUnderThreat,
    NullUnderThreatCut,
    QsLateMoves,
    QsTtStandPatRefine,
    QsTtStandPatFlip,
    LmpSkipsImproving,
    NullSurplus,
    HistoryPruneCandidates,
    LmrChildCutoffs,
    LmrQuietWithCont,
    CutoffsQuietsAhead3,
    QuietCutoffs,
    CaptureCutoffs,
    NodesTwoCaptures,
    CorrectionAtLeast32,
    CorrectionAtLeast64,
    SeeCaptureCandidates,
    HindsightDeeper,
    HindsightShallower,
    ProbcutAttempts,
    ProbcutTtSkip,
    ProbcutCuts,
    ProbcutAtNonCut,
    FailLowNoCorrection,
    LmrQuietsTtCapture,
    RazorCandidates,
    FailLowPrevQuiet,
    EvalChangePrevQuiet,
    TtCutPrevQuiet,
    OrderPrevCapture,
    OrderInCheck,
    QsTwoCaptures,
    QsSeeNearMargin,
    QsCapturesSearched,
    QsFutileCaptures,
    QsQuietEvasionNodes,
    ProbcutImproving,
    SmallProbcut,
    NullBelowDepthMargin,
    NullAtNonCut,
    LmpSkips,
    HistoryPruneHalf,
);

const N: usize = NAMES.len();

/// The counts, with what the conditions read from a node's parent: the cutoffs its children made,
/// the reduction it was searched at and the move into it.
pub(super) struct Triggers {
    pub(super) n: [Counter; N],
    pub(super) cutoffs: [u32; MAX_PLY + 2],
    pub(super) reduction: [u32; MAX_PLY + 2],
    pub(super) moved: [Move; MAX_PLY + 2],
    pub(super) cut: [bool; MAX_PLY + 2],
}

impl Default for Triggers {
    fn default() -> Self {
        Self {
            n: [Counter::default(); N],
            cutoffs: [0; MAX_PLY + 2],
            reduction: [0; MAX_PLY + 2],
            moved: [Move::NULL; MAX_PLY + 2],
            cut: [false; MAX_PLY + 2],
        }
    }
}

impl Triggers {
    #[inline]
    pub(super) fn hit(&mut self, t: T, hit: bool) {
        self.n[t as usize].add_if(hit);
    }

    #[cfg(feature = "counters")]
    pub(super) fn read(&self) -> Vec<u64> {
        self.n.iter().copied().map(Counter::get).collect()
    }

    /// The move into the node at `ply`, quiet and made by the main search.
    pub(super) fn quiet_into(&self, ply: usize) -> bool {
        ply.checked_sub(1)
            .and_then(|up| self.moved.get(up))
            .is_some_and(|m| !m.is_null() && !m.is_noisy())
    }

    pub(super) fn capture_into(&self, ply: usize) -> bool {
        ply.checked_sub(1)
            .and_then(|up| self.moved.get(up))
            .is_some_and(|m| !m.is_null() && m.is_noisy())
    }
}

/// A piece of the side to move, other than a pawn or the king, attacked by a lesser enemy piece.
pub(super) fn threatened(board: &Board) -> bool {
    let us = board.side_to_move();
    let them = us.flip();
    let occupied = board.occupied();
    let ours =
        board.by_colour(us) & !(board.by_type(PieceType::Pawn) | board.by_type(PieceType::King));
    for sq in ours {
        let Some(piece) = board.piece_at(sq) else {
            continue;
        };
        let worth = see::value(piece.piece_type());
        for from in board.attackers_to(sq, occupied) & board.by_colour(them) {
            let Some(attacker) = board.piece_at(from) else {
                continue;
            };
            if attacker.piece_type() != PieceType::King && see::value(attacker.piece_type()) < worth
            {
                return true;
            }
        }
    }
    false
}

/// What a capture takes, an en passant capture a pawn.
pub(super) fn taken(board: &Board, m: Move) -> i32 {
    if m.is_en_passant() {
        return see::value(PieceType::Pawn);
    }
    board
        .piece_at(m.to_sq())
        .map_or(0, |p| see::value(p.piece_type()))
}

/// The table's score at `ply` where it can be read as one: not a move-only entry, not decided.
fn usable(hit: &crate::tt::Hit, ply: usize) -> Option<Score> {
    if hit.score == crate::tt::MOVE_ONLY {
        return None;
    }
    let s = crate::score::from_tt(hit.score, ply);
    (!crate::score::is_decisive(s)).then_some(s)
}

/// Whether the table's bound says the true value lies past `eval` in the direction it moves it.
fn agrees(bound: crate::tt::Bound, s: Score, eval: Score) -> bool {
    match bound {
        crate::tt::Bound::Exact => s != eval,
        crate::tt::Bound::Lower => s > eval,
        crate::tt::Bound::Upper => s < eval,
    }
}

impl<S: super::Settings> super::Search<'_, S> {
    /// The conditions read once a node has its evaluation, before any rule below it returns.
    #[allow(clippy::too_many_arguments, reason = "a diagnostic")]
    pub(super) fn node_triggers(
        &mut self,
        board: &Board,
        key: u64,
        depth: u32,
        ply: usize,
        alpha: Score,
        beta: Score,
        kind: super::Expected,
        raw: Option<Score>,
    ) {
        use crate::score::is_decisive;
        use crate::tune::Tunable;
        let evals = &self.heuristics.evals;
        let eval = evals[ply];
        let before = ply.checked_sub(1).and_then(|up| evals[up]);
        let improving = super::pruning::improving(evals, ply);
        let plies = Score::try_from(depth).unwrap_or(Score::MAX);
        let margin = self.tunables.get(Tunable::ReverseFutilityMargin);
        let null_window = beta == alpha + 1;
        let rfp =
            eval.is_some() && null_window && !is_decisive(beta) && board.halfmove_clock() < 100;
        let hit = self.tt.probe(key);
        let frames = &self.heuristics.frames;
        let continued = ply >= 2 && frames[ply - 1].is_some() && frames[ply - 2].is_some();
        let tunables = self.tunables;
        let t = &mut self.stats.triggers;
        if let Some(slot) = t.cutoffs.get_mut(ply + 1) {
            *slot = 0;
        }
        t.cut[ply] = kind == super::Expected::Cut;
        t.hit(T::MainNodes, true);
        t.hit(T::MainEvalNodes, raw.is_some());
        let Some(e) = eval else {
            return;
        };
        t.hit(T::RfpEligible, rfp);
        t.hit(T::RfpImproving, rfp && improving);
        let cuts =
            |margin_plies: Score| e.saturating_sub(margin.saturating_mul(margin_plies)) >= beta;
        t.hit(
            T::RfpImprovingFlip,
            rfp && improving && !cuts(plies) && cuts(plies - 1),
        );
        if let Some(hit) = &hit
            && let Some(stored) = usable(hit, ply)
            && agrees(hit.bound, stored, e)
        {
            t.hit(T::TtEvalRefine, true);
            let rfp_cut = |value: Score| value.saturating_sub(margin.saturating_mul(plies)) >= beta;
            t.hit(
                T::TtEvalRefineFlipsRfp,
                rfp && rfp_cut(stored) != rfp_cut(e),
            );
            let futile =
                |value: Score| super::pruning::futile_node(&tunables, Some(value), depth, alpha);
            t.hit(
                T::TtEvalRefineFlipsFutility,
                null_window && futile(stored) != futile(e),
            );
        }
        t.hit(T::ContCorrectionNodes, continued);
        if let Some(uncorrected) = raw {
            let shift = (e - uncorrected).abs();
            t.hit(T::CorrectionAtLeast32, shift >= 32);
            t.hit(T::CorrectionAtLeast64, shift >= 64);
        }
        let reduced = t.reduction[ply];
        t.hit(T::HindsightDeeper, reduced >= 3);
        t.hit(
            T::HindsightShallower,
            reduced >= 1 && depth >= 2 && before.is_some_and(|parent| e + parent > 177),
        );
        let razor = 485 + 281 * plies.min(64) * plies.min(64);
        t.hit(
            T::RazorCandidates,
            null_window && !is_decisive(alpha) && e < alpha.saturating_sub(razor),
        );
        t.hit(
            T::EvalChangePrevQuiet,
            before.is_some() && t.quiet_into(ply),
        );
        if let Some(hit) = &hit
            && let Some(stored) = usable(hit, ply)
        {
            t.hit(
                T::SmallProbcut,
                hit.bound == crate::tt::Bound::Lower
                    && i64::from(hit.depth) >= i64::from(depth) - 4
                    && !is_decisive(beta)
                    && stored >= beta.saturating_add(400),
            );
        }
    }

    /// At a null move the rule tries, before its search.
    pub(super) fn null_triggers(
        &mut self,
        board: &Board,
        depth: u32,
        ply: usize,
        beta: Score,
    ) -> (bool, bool) {
        let e = self.heuristics.evals[ply].unwrap_or(beta);
        let hit = self.tt.probe(board.key());
        let upper_below = hit.as_ref().is_some_and(|hit| {
            hit.bound == crate::tt::Bound::Upper && usable(hit, ply).is_some_and(|s| s < beta)
        });
        let threat = threatened(board);
        let plies = Score::try_from(depth).unwrap_or(Score::MAX).min(64);
        let t = &mut self.stats.triggers;
        t.hit(T::NullAttempts, true);
        t.hit(T::NullUpperBelowBeta, upper_below);
        t.hit(T::NullUnderThreat, threat);
        t.hit(T::NullSurplus, e.saturating_sub(beta) >= 200);
        t.hit(
            T::NullBelowDepthMargin,
            e < beta.saturating_add(390 - 18 * plies),
        );
        t.hit(T::NullAtNonCut, !t.cut[ply]);
        (upper_below, threat)
    }

    /// At a `ProbCut` attempt, before its captures.
    pub(super) fn probcut_triggers(
        &mut self,
        board: &Board,
        depth: u32,
        ply: usize,
        raised: Score,
    ) {
        let hit = self.tt.probe(board.key());
        let skip = hit.as_ref().is_some_and(|hit| {
            u32::from(hit.depth) + 3 >= depth && usable(hit, ply).is_some_and(|s| s < raised)
        });
        let improving = super::pruning::improving(&self.heuristics.evals, ply);
        let t = &mut self.stats.triggers;
        t.hit(T::ProbcutAttempts, true);
        t.hit(T::ProbcutTtSkip, skip);
        t.hit(T::ProbcutAtNonCut, !t.cut[ply]);
        t.hit(T::ProbcutImproving, improving);
    }

    /// A quiescence node out of check, at its stand pat.
    pub(super) fn quiescence_triggers(
        &mut self,
        key: u64,
        ply: usize,
        stand_pat: Score,
        beta: Score,
    ) {
        let hit = self.tt.probe(key);
        let t = &mut self.stats.triggers;
        t.hit(T::QsNodes, true);
        if let Some(hit) = &hit
            && let Some(s) = usable(hit, ply)
            && agrees(hit.bound, s, stand_pat)
        {
            t.hit(T::QsTtStandPatRefine, true);
            t.hit(T::QsTtStandPatFlip, (s >= beta) != (stand_pat >= beta));
        }
    }
}
