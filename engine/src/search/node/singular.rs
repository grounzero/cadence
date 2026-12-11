// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether the table's move is singular: the node searched again without it, shallower and on a
//! null window below the stored score, either falls short and the move is extended, or cuts.

use cadence_core::Move;

use crate::position::Position;
use crate::score::{self, ABORTED, Score};
use crate::search::depth::{singular_admission, singular_beta, verification_depth};
use crate::search::{Expected, Search};
use crate::tt::Hit;
use crate::tune::Tunable;

impl<S: crate::search::Settings> Search<'_, S> {
    /// `Ok` says whether the table's move is singular: this node searched again without it falls
    /// short of the singular beta. `Err` is the node's value, after a stop or where the search
    /// without it reaches a singular beta at or above beta, which multicut returns.
    pub(super) fn singular_verdict(
        &mut self,
        board: &mut Position,
        listed: Option<Hit>,
        depth: u32,
        ply: usize,
        kind: Expected,
        beta: Score,
    ) -> Result<bool, Score> {
        let admitted = singular_admission(listed, depth, ply, &self.tunables);
        let (Some(hit), Some(s_beta)) = (listed, admitted) else {
            return Ok(false);
        };
        // A node once on the PV and not now takes the margin twice, so its move is found singular
        // less often there.
        let s_beta = if self.tt_pv[ply] && kind != Expected::Pv {
            singular_beta(s_beta, depth, self.tunables.get(Tunable::SingularMargin))
        } else {
            s_beta
        };
        if score::is_decisive(s_beta) {
            return Ok(false);
        }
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
        Ok(v < s_beta)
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
