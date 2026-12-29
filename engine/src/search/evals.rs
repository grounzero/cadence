// SPDX-License-Identifier: GPL-3.0-or-later

//! Where a node's evaluation comes from: the table if it is stored there, otherwise the net or the
//! handcrafted evaluation, then a correction learned from earlier searches.

use cadence_core::Colour;

use super::Search;
use crate::correction_history::CorrectionKeys;
use crate::eval;
use crate::position::Position;
use crate::score::{self, Score};

impl<S: crate::search::Settings> Search<'_, S> {
    /// Returns the uncorrected evaluation, which is what the table stores, and keeps the corrected
    /// one for this ply. Call it before the node updates the correction history, or the correction
    /// would already know this node's own result.
    pub(super) fn corrected_eval(
        &mut self,
        board: &Position,
        ply: usize,
        in_check: bool,
        keys: &CorrectionKeys,
        side: Colour,
        stored: Option<Score>,
    ) -> Option<Score> {
        // With a move left out, this same position has just been evaluated and its value is still
        // kept for this ply. Nothing is returned because such a node stores nothing.
        if !self.excluded[ply].is_null() {
            return None;
        }
        if in_check {
            self.heuristics.evals[ply] = None;
            return None;
        }
        let raw = match stored {
            Some(eval) => self.table_eval(board, eval),
            None => self.static_eval(board),
        };
        let correction = self.heuristics.corrhist.correction(keys, side);
        self.stats.corrhist_applied.add_if(correction != 0);
        self.heuristics.evals[ply] = Some(score::corrected_by(raw, correction));
        Some(raw)
    }

    /// The margins widen by this, because the evaluation is often wrong where the correction is
    /// large.
    pub(super) fn doubt(
        &self,
        ply: usize,
        keys: &CorrectionKeys,
        side: Colour,
        raw: Option<Score>,
    ) -> i32 {
        let correction = match (self.heuristics.evals[ply], raw) {
            (None, _) => 0,
            (Some(corrected), Some(raw)) => score::gap(corrected, raw),
            // With a move left out there is no raw evaluation to compare with.
            (Some(_), None) => self.heuristics.corrhist.correction(keys, side),
        };
        correction.abs() / 2
    }

    /// Debug builds evaluate the board again, to catch a stored evaluation that does not belong to
    /// it.
    pub(super) fn table_eval(&mut self, board: &Position, eval: Score) -> Score {
        self.stats.table_evals.add_one();
        debug_assert_eq!(
            eval,
            board.net_eval().unwrap_or_else(|| eval::evaluate(board)),
            "the table's evaluation is not the board's"
        );
        eval
    }

    pub(super) fn static_eval(&mut self, board: &Position) -> Score {
        self.stats.static_evals.add_one();
        board
            .net_eval()
            .unwrap_or_else(|| eval::evaluate_cached(board, &mut self.pawns))
    }
}
