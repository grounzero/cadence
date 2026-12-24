// SPDX-License-Identifier: GPL-3.0-or-later

//! Where a node gets its evaluation: the evaluation itself, the table's bound on it and the correction history's adjustment.

use cadence_core::Colour;

use super::Search;
use crate::correction_history::CorrectionKeys;
use crate::eval;
use crate::position::Position;
use crate::score::{self, Score};

impl<S: crate::search::Settings> Search<'_, S> {
    /// The static evaluation, with the corrected one written to the node's row, read before the
    /// node folds anything in so no correction has seen the score it will be scored against.
    /// `stored` is the table's, which is the board's own reading.
    pub(super) fn corrected_eval(
        &mut self,
        board: &Position,
        ply: usize,
        in_check: bool,
        keys: &CorrectionKeys,
        side: Colour,
        stored: Option<Score>,
    ) -> Option<Score> {
        // The excluded node is its parent's position, whose row was written moments before, and it
        // stores nothing, so it needs no reading of its own.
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

    /// A debug build reads the board again, so a stored evaluation that is not the board's fails.
    pub(super) fn table_eval(&mut self, board: &Position, eval: Score) -> Score {
        self.stats.table_evals.add_one();
        debug_assert_eq!(
            eval,
            board.net_eval().unwrap_or_else(|| eval::evaluate(board)),
            "the table's evaluation is not the board's"
        );
        eval
    }

    /// The net's score where the position carries one, the handcrafted evaluation's otherwise.
    pub(super) fn static_eval(&mut self, board: &Position) -> Score {
        self.stats.static_evals.add_one();
        board
            .net_eval()
            .unwrap_or_else(|| eval::evaluate_cached(board, &mut self.pawns))
    }
}
