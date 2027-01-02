// SPDX-License-Identifier: GPL-3.0-or-later

//! Late move reductions: moves late in the order are searched less deeply first, because they
//! rarely matter.

use crate::position::Position;
use crate::score::{self, Score};
use crate::search::depth::{cut_node_reduction, history_reduction, pv_reduction, reduced_depth};
use crate::search::{Expected, REDUCTION_PLY, Search, Via};

impl<S: crate::search::Settings> Search<'_, S> {
    /// A reduced search that beats alpha is repeated at full depth before it is believed.
    #[allow(
        clippy::too_many_arguments,
        reason = "passing these as separate values measured 0.21% faster than grouping them in a shared type"
    )]
    pub(super) fn late_move(
        &mut self,
        board: &mut Position,
        child: u32,
        milli: u32,
        history: i32,
        ply: usize,
        alpha: Score,
        pv: bool,
        kind: Expected,
    ) -> Option<Score> {
        // The order matters: each step adjusts what the one before left, and none may create a
        // reduction where there was none.
        let shifted = history_reduction(&self.tunables, milli, history);
        let base = milli / REDUCTION_PLY;
        self.stats.history_reduced_less.add_if(shifted < base);
        self.stats.history_reduced_more.add_if(shifted > base);
        let lessened = pv_reduction(shifted, pv);
        self.stats.lmr_pv_lessened.add_if(lessened < shifted);
        let r = cut_node_reduction(lessened, kind == Expected::Cut);
        self.stats.lmr_cut_reduced_more.add_if(r > lessened);
        if r == 0 {
            let full = self.derive(kind, Via::Null);
            return self.child(board, child, ply, alpha, score::above(alpha), full);
        }
        self.stats.lmr_reductions.add_one();
        let reduced = reduced_depth(child, r);
        let cut = self.derive(kind, Via::Reduced);
        let score = self.child(board, reduced, ply, alpha, score::above(alpha), cut)?;
        if score > alpha {
            self.stats.lmr_researches.add_one();
            let full = self.derive(kind, Via::Null);
            return self.child(board, child, ply, alpha, score::above(alpha), full);
        }
        Some(score)
    }
}
