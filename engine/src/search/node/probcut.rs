// SPDX-License-Identifier: GPL-3.0-or-later

//! `ProbCut`: if a capture beats a target well above beta in a shallower search, the node ends
//! without generating its other moves.

use cadence_core::generate_noisy;

use crate::picker;
use crate::position::Position;
use crate::score::{self, ABORTED, Score};
use crate::search::pruning::{probcut_bound, probcut_depth};
use crate::search::{Expected, Search, Via};
use crate::static_exchange;

impl<S: crate::search::Settings> Search<'_, S> {
    /// Each capture is tried in the quiescence search first, because that is much cheaper than the
    /// reduced search. The value returned is never a mate or tablebase score.
    pub(super) fn probcut(
        &mut self,
        board: &mut Position,
        depth: u32,
        ply: usize,
        alpha: Score,
        beta: Score,
        kind: Expected,
    ) -> Option<Score> {
        // The capture tried here could be the very move that is left out.
        if !self.excluded[ply].is_null() {
            return None;
        }
        let eval = self.heuristics.evals[ply];
        let Some(raised) = probcut_bound(&self.tunables, eval, depth, alpha, beta) else {
            // Asked again as if the window were null, so that this counts only the nodes refused
            // because of the window alone.
            if !score::is_null_window(alpha, beta)
                && probcut_bound(&self.tunables, eval, depth, score::below(beta), beta).is_some()
            {
                self.stats.probcut_refused_window.add_one();
            }
            return None;
        };
        if board.halfmove_clock() >= 100 {
            return None;
        }
        let eval = eval?;
        self.stats.probcut_attempts.add_one();
        let mut noisy = generate_noisy(board);
        picker::sort_noisy(board, &mut noisy);
        let child = probcut_depth(&self.tunables, depth);
        for m in noisy.iter() {
            self.stats.probcut_exchanges.add_one();
            if !static_exchange::see_ge(board, m, score::gap(raised, eval)) {
                continue;
            }
            self.make(board, ply, m);
            // Nothing extends this capture, so the child starts from this node's count.
            self.extensions[ply + 1] = self.extensions[ply];
            let window = (score::below(raised), raised);
            let mut score = self.quiescence_child(board, ply, window.0, window.1);
            if score.is_some_and(|s| s >= raised) {
                self.stats.probcut_searches.add_one();
                let flipped = self.derive(kind, Via::Null);
                score = self.child(board, child, ply, window.0, window.1, flipped);
            }
            board.unmake_move(m);
            let Some(score) = score else {
                return Some(ABORTED);
            };
            if score >= raised {
                self.stats.probcut_cutoffs.add_one();
                return Some(if score::is_decisive(score) {
                    raised
                } else {
                    score
                });
            }
        }
        None
    }
}
