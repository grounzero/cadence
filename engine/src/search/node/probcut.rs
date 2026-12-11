// SPDX-License-Identifier: GPL-3.0-or-later

//! A capture whose reduced search beats a raised beta cuts the node before its moves are generated.

use cadence_core::generate_noisy;
use cadence_core::position::Board;

use super::lookup::Stored;
use crate::picker;
use crate::position::Position;
use crate::score::{self, ABORTED, Score};
use crate::search::pruning::{probcut_bound, probcut_depth};
use crate::search::{Expected, Search, Via};
use crate::see;
use crate::tt::Bound;

/// How far above beta a stored lower bound must lie for the small `ProbCut` to trust it.
const SMALL_PROBCUT_MARGIN: Score = 200;

/// How many plies shallower than the node that bound's entry may be. Only a node deeper than this
/// asks, so a shallow node never trusts a bound that a ply more would have overturned.
const SMALL_PROBCUT_SLACK: u32 = 4;

impl<S: crate::search::Settings> Search<'_, S> {
    /// The small `ProbCut`: a stored lower bound nearly as deep as the node and far above beta is
    /// trusted without a search. `stored` is `None` where an upcoming repetition voids the entry.
    pub(super) fn small_probcut(
        &mut self,
        board: &Board,
        key: u64,
        depth: u32,
        ply: usize,
        beta: Score,
        stored: Option<Stored>,
    ) -> Option<Score> {
        let raised = beta.saturating_add(SMALL_PROBCUT_MARGIN);
        let shallow = depth <= SMALL_PROBCUT_SLACK;
        if shallow || stored.is_none() || score::is_decisive(beta) || score::is_decisive(raised) {
            return None;
        }
        let shallowest = depth - SMALL_PROBCUT_SLACK;
        let (_, cut, _, entry) = self.probe(board, key, shallowest, ply, raised - 1, raised);
        let above = |(score, bound): Stored| {
            bound != Bound::Upper && score >= raised && !score::is_decisive(score)
        };
        (cut.is_some() && entry.is_some_and(above)).then_some(raised)
    }

    /// Each capture is screened by the quiescence search before the reduced search; a cutoff is
    /// never on the decided scale.
    pub(super) fn probcut(
        &mut self,
        board: &mut Position,
        depth: u32,
        ply: usize,
        alpha: Score,
        beta: Score,
        kind: Expected,
    ) -> Option<Score> {
        let eval = self.heuristics.evals[ply];
        let Some(raised) = probcut_bound(&self.tunables, eval, depth, alpha, beta) else {
            // Asked as though the window were null, so the counter sees only nodes the window
            // alone refused.
            if beta != alpha + 1
                && probcut_bound(&self.tunables, eval, depth, beta - 1, beta).is_some()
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
            if !see::see_ge(board, m, raised - eval) {
                continue;
            }
            self.make(board, ply, m);
            let mut score = -self.quiesce(board, ply + 1, -raised, -raised + 1);
            if score >= raised {
                self.stats.probcut_searches.add_one();
                let flipped = self.derive(kind, Via::Null);
                score = -self.negamax(board, child, ply + 1, -raised, -raised + 1, flipped);
            }
            board.unmake_move(m);
            if self.run.aborted {
                return Some(ABORTED);
            }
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
