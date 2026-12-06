// SPDX-License-Identifier: GPL-3.0-or-later

//! A later move's null-window search, reduced first and re-run when it beats alpha, a ply deeper or
//! shallower by how far it cleared the best score so far.

use crate::position::Position;
use crate::score::Score;
use crate::search::depth::{
    cut_node_reduction, history_reduction, pv_reduction, reduced_depth, research_depth,
};
use crate::search::{Expected, Search, Via};

impl<S: crate::search::Settings> Search<'_, S> {
    /// A reduced search that beats alpha is re-run before it is believed; returns the score and the
    /// depth it stands on, which a full-window search after it repeats.
    #[allow(
        clippy::too_many_arguments,
        reason = "passing these separately measured +0.21% faster than a shared node type (pull request 233 timing, 2026-11-08)"
    )]
    pub(super) fn late_move(
        &mut self,
        board: &mut Position,
        child: u32,
        base: u32,
        history: i32,
        ply: usize,
        alpha: Score,
        best: Score,
        pv: bool,
        kind: Expected,
    ) -> (Score, u32) {
        // The history term first, then the PV and cut-node terms on what each leaves, each counted
        // where it acted.
        let shifted = history_reduction(&self.tunables, base, history);
        self.stats.history_reduced_less.add_if(shifted < base);
        self.stats.history_reduced_more.add_if(shifted > base);
        let lessened = pv_reduction(shifted, pv);
        self.stats.lmr_pv_lessened.add_if(lessened < shifted);
        let r = cut_node_reduction(lessened, kind == Expected::Cut);
        self.stats.lmr_cut_reduced_more.add_if(r > lessened);
        if r == 0 {
            let full = self.derive(kind, Via::Null);
            let score = -self.negamax(board, child, ply + 1, -alpha - 1, -alpha, full);
            return (score, child);
        }
        self.stats.lmr_reductions.add_one();
        let reduced = reduced_depth(child, r);
        let cut = self.derive(kind, Via::Reduced);
        let score = -self.negamax(board, reduced, ply + 1, -alpha - 1, -alpha, cut);
        if score > alpha && !self.run.aborted {
            let again =
                research_depth(&self.tunables, child, score, best, ply + 1, self.root_depth);
            // A ply shallower can meet the reduced depth, whose answer then stands.
            if again > reduced {
                self.stats.lmr_researches.add_one();
                let full = self.derive(kind, Via::Null);
                let score = -self.negamax(board, again, ply + 1, -alpha - 1, -alpha, full);
                return (score, again);
            }
            return (score, again);
        }
        (score, child)
    }
}
