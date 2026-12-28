// SPDX-License-Identifier: GPL-3.0-or-later

//! What a node teaches the histories once it has been searched.

use cadence_core::position::Board;
use cadence_core::{Colour, Move};

use super::Search;
use super::node::Searched;
use crate::continuation_history::{self, OFFSETS};
use crate::correction_history::CorrectionKeys;
use crate::history;
use crate::score::{self, Score};
use crate::transposition_table::Bound;

impl<S: crate::search::Settings> Search<'_, S> {
    /// The quiet, continuation and correction histories, in that order.
    #[cfg(feature = "counters")]
    #[must_use]
    pub fn learned_written(&self) -> [bool; 3] {
        [
            !self.heuristics.history.is_clear(),
            !self.heuristics.conthist.is_clear(),
            !self.heuristics.corrhist.is_clear(),
        ]
    }

    /// The killers, the moves and the evaluations kept for each ply, in that order. A search with
    /// no legal move at the root ends straight after `begin`, so a test can use one to see what
    /// `begin` leaves.
    #[cfg(feature = "counters")]
    #[must_use]
    pub fn per_ply_written(&self) -> [bool; 3] {
        [
            self.heuristics
                .killers
                .iter()
                .flatten()
                .any(|&m| m != Move::NULL),
            self.heuristics.frames.iter().any(Option::is_some),
            self.heuristics.evals.iter().any(Option::is_some),
        ]
    }

    /// Learns only from a quiet best move and an ordinary score. A bound that points the wrong way
    /// says nothing about how far off the evaluation was.
    #[allow(
        clippy::too_many_arguments,
        reason = "passing a key measured 0.23% faster than reading it from the board again"
    )]
    pub(super) fn remember_correction(
        &mut self,
        keys: &CorrectionKeys,
        side: Colour,
        ply: usize,
        best: Score,
        best_move: Move,
        bound: Bound,
        depth: u32,
    ) {
        // With a move left out, the score is not the score of this position.
        if !self.excluded[ply].is_null() {
            return;
        }
        let Some(eval) = self.heuristics.evals[ply] else {
            return;
        };
        if score::is_decisive(best) || best_move == Move::NULL || best_move.is_noisy() {
            return;
        }
        let usable = match bound {
            Bound::Exact => true,
            Bound::Lower => best > eval,
            Bound::Upper => best < eval,
        };
        if usable {
            self.heuristics.corrhist.update(
                &self.tunables,
                keys,
                side,
                score::gap(best, eval),
                depth,
            );
            self.stats.corrhist_updates.add_one();
        }
    }

    /// The quiet move that ended the node is credited, and the quiet moves searched before it are
    /// marked down. `board` must be the node's own, with its moves taken back.
    pub(super) fn remember_history(
        &mut self,
        board: &Board,
        ply: usize,
        moves: &[Move],
        cut: usize,
        searched: &Searched,
        depth: u32,
    ) {
        let (passed, cut) = (&moves[..cut], moves[cut]);
        if cut.is_noisy() {
            return;
        }
        let us = board.side_to_move();
        let contexts = OFFSETS
            .map(|offset| continuation_history::context(&self.heuristics.frames, ply, offset));
        let bonus = history::bonus(&self.tunables, depth);
        self.heuristics.history.update(us, cut, bonus);
        let cut_to = continuation_history::piece_to(board, cut);
        for &context in contexts.iter().flatten() {
            self.heuristics.conthist.update(context, cut_to, bonus);
            self.stats.continuation_credits.add_one();
        }
        for (i, &beaten) in passed.iter().enumerate() {
            if beaten.is_noisy() || !searched.contains(i) {
                continue;
            }
            self.stats.history_debits.add_one();
            self.heuristics.history.update(us, beaten, -bonus);
            let beaten_to = continuation_history::piece_to(board, beaten);
            for &context in contexts.iter().flatten() {
                self.heuristics.conthist.update(context, beaten_to, -bonus);
                self.stats.continuation_debits.add_one();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::continuation_history;
    use crate::correction_history::CorrectionKeys;
    use crate::history;
    use crate::position::Position;
    use crate::score::points;
    use crate::search::Search;
    use crate::search::node::Searched;
    use crate::transposition_table::{Bound, Table};
    use cadence_core::position::Board;
    use cadence_core::{START_FEN, generate_legal, parse_uci};
    use std::sync::atomic::AtomicBool;

    /// A node in check has no evaluation, so there is no error to learn from. In the second
    /// position the rook gives no check, which shows that nothing else refuses the result.
    #[test]
    fn a_node_in_check_learns_no_correction() {
        let stop = AtomicBool::new(false);
        let tt = Table::new(1).expect("a one mebibyte table");
        let mut search = Search::new(&stop, &tt);
        for (fen, learned) in [
            ("4k3/8/8/8/8/8/8/R3K2r w Q - 0 1", 0),
            ("4k3/8/8/8/8/8/7r/R3K3 w Q - 0 1", 1),
        ] {
            let board = Position::new(Board::from_fen(fen).expect("a rook each"));
            let legal = generate_legal(&board);
            let quiet = legal.iter().find(|m| !m.is_noisy()).expect("a quiet move");
            let keys = CorrectionKeys::of(&board);
            let us = board.side_to_move();
            search.corrected_eval(&board, 1, board.in_check(), &keys, us, None);
            search.remember_correction(&keys, us, 1, points(50), quiet, Bound::Exact, 3);
            assert_eq!(search.stats.corrhist_updates.get(), learned, "{fen}");
        }
    }

    /// Reads the entries themselves, because the search's own counters leave out skipped moves
    /// before they count and so could not show this.
    #[test]
    fn a_cutoff_debits_the_quiet_move_searched_and_not_the_one_given_up() {
        let stop = AtomicBool::new(false);
        let tt = Table::new(1).expect("a one mebibyte table");
        let mut search = Search::new(&stop, &tt);
        let board = Board::from_fen(START_FEN).expect("the start position");
        let legal = generate_legal(&board);
        let quiet = |uci| parse_uci(&legal, uci).expect("a legal move");
        let (tried, given_up, cutter) = (quiet("g1f3"), quiet("b1c3"), quiet("e2e4"));
        let mut searched = Searched::default();
        searched.set(0);
        // Any two rows will do for the moves one and two plies earlier.
        let contexts = [200, 100];
        search.heuristics.frames[..2].copy_from_slice(&contexts.map(Some));
        search.remember_history(&board, 2, &[tried, given_up, cutter], 2, &searched, 6);

        let bonus = history::bonus(&search.tunables, 6);
        let side = board.side_to_move();
        for (m, expected) in [(tried, -bonus), (given_up, 0), (cutter, bonus)] {
            assert_eq!(
                search.heuristics.history.get(side, m),
                expected,
                "the butterfly, {m:?}"
            );
            for context in contexts {
                let entry = search.heuristics.conthist.row(context)
                    [continuation_history::piece_to(&board, m)];
                assert_eq!(i32::from(entry), expected, "row {context}, {m:?}");
            }
        }
    }
}
