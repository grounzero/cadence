// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether the table's move is singular: the node searched again without it, shallower and on a
//! null window below the stored score, either falls short and the move is extended, or cuts, or
//! reaches it and the move may be searched shallower.

use cadence_core::Move;

use crate::position::Position;
use crate::score::{self, ABORTED, Score};
use crate::search::depth::{DOUBLE_MARGIN, singular_admission, verification_depth};
use crate::search::{Expected, Search};
use crate::tt::Hit;

impl<S: crate::search::Settings> Search<'_, S> {
    /// `Ok` is the plies the table's move asks to be extended by: one where this node searched
    /// again without it falls short of the singular beta, two off the PV where it falls short by
    /// the double margin, and minus one where it reaches it and the stored score already beats
    /// beta or the node is an expected cut node. `Err` is the node's value, after a stop or where
    /// multicut returns a singular beta at or above beta.
    pub(super) fn singular_verdict(
        &mut self,
        board: &mut Position,
        listed: Option<Hit>,
        depth: u32,
        ply: usize,
        kind: Expected,
        beta: Score,
    ) -> Result<i32, Score> {
        let admitted = singular_admission(listed, depth, ply, &self.tunables);
        let (Some(hit), Some(s_beta)) = (listed, admitted) else {
            return Ok(0);
        };
        let (cut, pv) = (kind == Expected::Cut, kind == Expected::Pv);
        // An open window's verification is expected to fail low where the move is singular.
        let kind = if kind == Expected::Pv {
            Expected::All
        } else {
            kind
        };
        let v = self.singular(board, depth, ply, hit.mv, s_beta, kind);
        if self.run.aborted {
            return Err(ABORTED);
        }
        if v >= s_beta && s_beta >= beta {
            self.stats.multicut_cutoffs.add_one();
            return Err(s_beta);
        }
        if v < s_beta {
            let double = !pv && v < s_beta.saturating_sub(DOUBLE_MARGIN);
            return Ok(1 + i32::from(double));
        }
        // Another move reaches the singular beta too, so where the table already says the node
        // cuts, its move is searched a ply shallower.
        let tt_score = score::from_tt(hit.score, ply);
        Ok(-i32::from(tt_score >= beta || cut))
    }

    /// This node again at the verification depth with `excluded` left out, on the null window
    /// below the singular beta. The slot is cleared before an abort is read.
    pub(super) fn singular(
        &mut self,
        board: &mut Position,
        depth: u32,
        ply: usize,
        excluded: Move,
        s_beta: Score,
        kind: Expected,
    ) -> Score {
        self.stats.singular_tests.add_one();
        self.stats.singular_nested.add_if(self.verifying > 0);
        let before = self.run.nodes;
        self.verifying += 1;
        self.excluded[ply] = excluded;
        let at = verification_depth(depth);
        let v = self.negamax(board, at, ply, s_beta - 1, s_beta, kind);
        self.excluded[ply] = Move::NULL;
        self.verifying -= 1;
        if self.verifying == 0 {
            self.stats.singular_nodes.add(self.run.nodes - before);
        }
        if self.run.aborted {
            return ABORTED;
        }
        v
    }
}
