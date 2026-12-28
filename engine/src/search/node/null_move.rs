// SPDX-License-Identifier: GPL-3.0-or-later

//! The null move: if passing the turn still beats beta after a shallower search, a real move almost
//! certainly would too.

#[cfg(debug_assertions)]
use cadence_core::Move;

use crate::position::Position;
use crate::score::{self, ABORTED, Score};
use crate::search::depth::{null_reduction, null_surplus};
use crate::search::pruning::has_non_pawn_material;
use crate::search::{Expected, Search};

impl<S: crate::search::Settings> Search<'_, S> {
    pub(super) fn null_move(
        &mut self,
        board: &mut Position,
        depth: u32,
        ply: usize,
        alpha: Score,
        beta: Score,
        refused: bool,
    ) -> Option<Score> {
        // With a move left out, the question is whether another move is good enough, and passing
        // cannot answer it.
        let admitted = self.excluded[ply].is_null()
            && self.heuristics.evals[ply].is_some_and(|eval| eval >= beta)
            && score::is_null_window(alpha, beta)
            && !score::is_decisive(beta)
            && board.plies_from_null() != 0
            && board.halfmove_clock() < 100;
        if !admitted {
            return None;
        }
        if !has_non_pawn_material(board) {
            self.stats.null_refused_material.add_one();
            return None;
        }
        if refused {
            self.stats.null_refused_table.add_one();
            return None;
        }
        self.stats.null_attempts.add_one();
        let surplus = self.heuristics.evals[ply].map_or(0, |eval| null_surplus(eval, beta));
        let r = null_reduction(&self.tunables, depth).saturating_add(surplus);
        let reduced = depth.saturating_sub(r.saturating_add(1));
        // There is no move here for the child's histories to look back on, and none to extend.
        self.heuristics.frames[ply] = None;
        self.extensions[ply + 1] = self.extensions[ply];
        #[cfg(debug_assertions)]
        {
            self.moved[ply] = Move::NULL;
        }
        board.make_null_move();
        // The null move only cuts if the opponent, now to move, cannot do better, so the child is
        // expected to fail low.
        let score = self.child(board, reduced, ply, score::below(beta), beta, Expected::All);
        board.unmake_null_move();
        let Some(score) = score else {
            return Some(ABORTED);
        };
        if score >= beta {
            self.stats.null_cutoffs.add_one();
            return Some(if score::is_decisive(score) {
                beta
            } else {
                score
            });
        }
        None
    }
}
