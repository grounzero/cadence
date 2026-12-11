// SPDX-License-Identifier: GPL-3.0-or-later

//! What a search writes to its tables as it learns, and the readers that say which rows it wrote.

use cadence_core::position::Board;
use cadence_core::{Colour, Move};

use super::node::Searched;
use super::{NODE_PUBLISH_INTERVAL, Search};
use crate::conthist::{self, OFFSETS};
use crate::corrhist::CorrectionKeys;
use crate::history;
use crate::score::{self, Score};
use crate::tt::Bound;

impl<S: crate::search::Settings> Search<'_, S> {
    /// Whether the quiet, continuation and correction tables the search holds now, its own or a
    /// lent set, have any entry written, in that order.
    #[cfg(feature = "counters")]
    #[must_use]
    pub fn learned_written(&self) -> [bool; 3] {
        [
            !self.heuristics.history.is_clear(),
            !self.heuristics.conthist.is_clear(),
            !self.heuristics.corrhist.is_clear(),
        ]
    }

    /// Whether the killers, the move frames and the per-ply evaluations hold anything, in that
    /// order. A run with no legal move at the root returns straight after `begin`, so it reads them
    /// as `begin` left them.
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

    /// The same for the first iterations only, as the rule read them when the last of these
    /// completed.
    pub(super) fn drop_scale_of(&self, roots: &[(Move, Score)]) -> u64 {
        if self.run.root_count == 1 {
            return 1000;
        }
        let tail = &roots[roots.len().saturating_sub(crate::time::DROP_WINDOW + 1)..];
        let mut scores: [Score; crate::time::DROP_WINDOW + 1] = [0; crate::time::DROP_WINDOW + 1];
        for (slot, &(_, s)) in scores.iter_mut().zip(tail) {
            *slot = s;
        }
        crate::time::drop_scale(&scores[..tail.len()])
    }

    #[inline]
    pub(super) fn visit(&mut self, ply: usize) {
        self.run.nodes += 1;
        self.run.seldepth = self.run.seldepth.max(ply);
        if self.run.nodes & (NODE_PUBLISH_INTERVAL - 1) == 0 {
            self.publish_nodes();
        }
    }

    /// Disqualified: no static reading, a decided score, a noisy or absent best move, or a bound
    /// pointing against the difference.
    #[allow(
        clippy::too_many_arguments,
        reason = "passing the keys and side follows pull request 231, where passing the pawn key measured +0.23% faster than reading it from the board (2026-11-08)"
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
            self.heuristics
                .corrhist
                .update(&self.tunables, keys, side, best - eval, depth);
            self.stats.corrhist_updates.add_one();
        }
    }

    /// The quiet move that reached a node failing low is credited as a cutoff's move is, in the
    /// butterfly of its side and in each row above it, since nothing here refuted it.
    pub(super) fn reward_prior(&mut self, board: &Board, ply: usize, depth: u32) {
        let Some(up) = ply.checked_sub(1) else {
            return;
        };
        let prior = self.heuristics.played[up];
        let Some(prior_to) = self.heuristics.frames[up].filter(|_| !prior.is_noisy()) else {
            return;
        };
        let bonus = history::bonus(&self.tunables, depth);
        let them = board.side_to_move().flip();
        self.heuristics.history.update(them, prior, bonus);
        for offset in OFFSETS {
            if let Some(context) = conthist::context(&self.heuristics.frames, up, offset) {
                let column = usize::from(prior_to);
                self.heuristics.conthist.update(context, column, bonus);
            }
        }
    }

    /// Credits the cutter, `moves[cut]`, and debits every quiet move tried before it, in the
    /// butterfly and in each continuation row the node's frames name. The board is the node's, its
    /// moves unmade.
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
        let contexts =
            OFFSETS.map(|offset| conthist::context(&self.heuristics.frames, ply, offset));
        let bonus = history::bonus(&self.tunables, depth);
        self.heuristics.history.update(us, cut, bonus);
        let cut_to = conthist::piece_to(board, cut);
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
            let beaten_to = conthist::piece_to(board, beaten);
            for &context in contexts.iter().flatten() {
                self.heuristics.conthist.update(context, beaten_to, -bonus);
                self.stats.continuation_debits.add_one();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::conthist;
    use crate::history;
    use crate::search::Search;
    use crate::search::node::Searched;
    use crate::tt::Table;
    use cadence_core::position::Board;
    use cadence_core::{START_FEN, generate_legal, parse_uci};
    use std::sync::atomic::AtomicBool;

    /// A cutoff after a quiet move the node searched and one it gave up, read in the entries
    /// themselves: a search's own counters filter before they count, so they cannot see this.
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
        // Any two rows, as the moves one and two plies above the node.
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
                let entry = search.heuristics.conthist.row(context)[conthist::piece_to(&board, m)];
                assert_eq!(i32::from(entry), expected, "row {context}, {m:?}");
            }
        }
    }

    /// A node failing low credits the quiet move that reached it, for the side that played it, in
    /// the butterfly and the row above it; a pass credits nothing.
    #[test]
    fn a_fail_low_credits_the_quiet_move_that_reached_it() {
        let stop = AtomicBool::new(false);
        let tt = Table::new(1).expect("a one mebibyte table");
        let mut search = Search::new(&stop, &tt);
        let before = Board::from_fen(START_FEN).expect("the start position");
        let legal = generate_legal(&before);
        let prior = parse_uci(&legal, "g1f3").expect("a legal move");
        let after = "rnbqkbnr/pppppppp/8/8/8/5N2/PPPPPPPP/RNBQKB1R b KQkq - 1 1";
        let after = Board::from_fen(after).expect("the position after it");
        search.heuristics.frames[0] = Some(100);
        search.heuristics.frames[1] = conthist::frame(&before, prior);
        search.heuristics.played[1] = prior;
        search.reward_prior(&after, 2, 6);
        let bonus = history::bonus(&search.tunables, 6);
        let white = before.side_to_move();
        assert_eq!(search.heuristics.history.get(white, prior), bonus);
        let column = conthist::piece_to(&before, prior);
        let entry = search.heuristics.conthist.row(100)[column];
        assert_eq!(i32::from(entry), bonus);

        search.heuristics.frames[1] = None;
        search.heuristics.played[1] = cadence_core::Move::NULL;
        search.reward_prior(&after, 2, 6);
        assert_eq!(search.heuristics.history.get(white, prior), bonus);
    }
}
