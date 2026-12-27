// SPDX-License-Identifier: GPL-3.0-or-later

//! The table's move is singular if no other move comes close to its stored score. To find out, the
//! node is searched again without that move, less deeply, and this second search is called its
//! verification.

use cadence_core::Move;

use crate::position::Position;
use crate::score::{self, ABORTED, Score};
use crate::search::depth::{singular_admission, verification_depth};
use crate::search::{Expected, Search};
use crate::transposition_table::Hit;

impl<S: crate::search::Settings> Search<'_, S> {
    /// `Ok` is how many plies to add to the table's move: 1 if it is singular, and -1 if another
    /// move comes close to it and the node looks likely to cut. `Err` ends the node with the value
    /// inside, either because the search was stopped or because another move beats `beta` too,
    /// which is called multicut.
    pub(super) fn singular_verdict(
        &mut self,
        board: &mut Position,
        listed: Option<Hit>,
        depth: u32,
        ply: usize,
        kind: Expected,
        (beta, ceiling): (Score, Score),
    ) -> Result<i32, Score> {
        let admitted = singular_admission(listed, depth, ply, &self.tunables);
        let (Some(hit), Some(s_beta)) = (listed, admitted) else {
            return Ok(0);
        };
        let cut = kind == Expected::Cut;
        // The verification's window is closed, so a PV node's kind cannot be kept. It becomes
        // `All`, because the verification fails low when the move is singular; any other node
        // keeps its own.
        let kind = if kind == Expected::Pv {
            Expected::All
        } else {
            kind
        };
        let v = self.singular(board, depth, ply, hit.mv, s_beta, kind);
        if self.run.aborted {
            return Err(ABORTED);
        }
        if v < s_beta {
            return Ok(1);
        }
        // When `beta` is a mate or tablebase score, a shallower search is not enough to judge the
        // move by. A ceiling below the singular beta means the tablebases prove that score wrong.
        if score::is_decisive(beta) || s_beta > ceiling {
            return Ok(0);
        }
        // The verification is shallow and leaves a move out, so a mate or tablebase score it finds,
        // or one the tablebases prove too high, shows only that the singular beta was reached.
        let proven = if score::is_decisive(v) || v > ceiling {
            s_beta
        } else {
            v
        };
        if proven >= beta {
            self.stats.multicut_cutoffs.add_one();
            return Err(proven);
        }
        // Another move comes close, so if the node is likely to cut whichever is tried first, the
        // table's move needs less depth.
        Ok(-i32::from(cut || score::from_tt(hit.score, ply) >= beta))
    }

    /// The move's slot is cleared before the stop is checked, so that a stopped search does not
    /// leave a move marked as left out.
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
        // The verification is at the same ply, so it overwrites this limit with one for its own
        // lower depth.
        let reach = self.reach[ply];
        let at = verification_depth(depth);
        let v = self.negamax(board, at, ply, score::below(s_beta), s_beta, kind);
        self.reach[ply] = reach;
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
