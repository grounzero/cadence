// SPDX-License-Identifier: GPL-3.0-or-later

//! A capture whose reduced search beats a raised beta cuts the node before its moves are generated.

use cadence_core::generate_noisy;

use super::lookup::Stored;
use super::stored_depth;
use crate::picker;
use crate::position::Position;
use crate::score::{self, ABORTED, INFINITE, Score};
use crate::search::pruning::{improving, probcut_bound, probcut_depth};
use crate::search::{Expected, Search, Via};
use crate::see;
use crate::tt::Bound;

/// How many plies shallower than the node an entry may be and still say the probe will not cut.
const PROBCUT_TABLE_SLACK: u32 = 3;

impl<S: crate::search::Settings> Search<'_, S> {
    /// Each capture is screened by the quiescence search before the reduced search; a cutoff is
    /// never on the decided scale. `stored` is `None` where the node's entry may not be read, and
    /// `raw` is the node's static evaluation, which a cutoff's entry keeps.
    #[allow(
        clippy::too_many_arguments,
        reason = "the node's own values and its table entry, as the preamble's other rules take them"
    )]
    pub(super) fn probcut(
        &mut self,
        board: &mut Position,
        depth: u32,
        ply: usize,
        alpha: Score,
        beta: Score,
        kind: Expected,
        stored: Option<Stored>,
        raw: Option<Score>,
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
        // An improving node's evaluation is likelier to hold, so its bar is a quarter of the
        // margin lower.
        let rising = improving(&self.heuristics.evals, ply);
        let raised = raised - i32::from(rising) * (raised - beta) / 4;
        if board.halfmove_clock() >= 100 {
            return None;
        }
        // An entry nearly as deep as the node already scored it below the raised beta, with any
        // bound, so no capture is likely to beat it.
        if stored.is_some() {
            let (key, shallowest) = (board.key(), depth.saturating_sub(PROBCUT_TABLE_SLACK));
            let (_, read, _, _) = self.probe(board, key, shallowest, ply, INFINITE, -INFINITE);
            if read.is_some_and(|score| score < raised) {
                return None;
            }
        }
        let eval = eval?;
        self.stats.probcut_attempts.add_one();
        let mut noisy = generate_noisy(board);
        picker::sort_noisy(board, &mut noisy);
        // A ply shallower where improving, where the bar is likelier to hold.
        let verified = probcut_depth(&self.tunables, depth);
        let child = verified.saturating_sub(u32::from(rising));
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
                // A lower bound at the verification's depth plus one, as the node would have
                // stored had it searched the capture itself.
                let at = stored_depth(board, child + 1);
                self.store(board.key(), ply, at, score, m, Bound::Lower, raw);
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
