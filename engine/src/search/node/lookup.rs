// SPDX-License-Identifier: GPL-3.0-or-later

//! What the transposition table and the tablebases say about a node, asked before any move is
//! generated, and what a node stores.

use cadence_core::Move;
use cadence_core::position::Board;

use super::exit::{NoMoveLeftOut, NodeValue, TableLimits};
use crate::score::{self, DRAW, INFINITE, Score, mated_in};
use crate::search::Search;
use crate::search::depth::line_plies;
use crate::syzygy::Wdl;
use crate::transposition_table::{Bound, Hit, StoredScore};

/// The table does not know the fifty-move count. From this count on, a stored score may rest on a
/// line that the draw now cuts short, so only the stored move is used.
const CUTOFF_CLOCK: u8 = 90;

/// A tablebase win or loss is certain only when the fifty-move count is zero, and may be a draw
/// later. At this depth the check in `probe` refuses the score at any other count.
pub(super) const TABLE_DEPTH: u32 = 49;
const _: () = assert!(line_plies(TABLE_DEPTH) == 99);

/// `None` when the score is not a mate. Values past the mates, which a node that searched no move
/// can store, count as not a mate.
fn plies_to_mate(written: Score) -> Option<u32> {
    let magnitude = score::value(written).abs();
    let mate = score::value(score::MATE);
    (score::value(score::MATE_IN_MAX_PLY)..=mate)
        .contains(&magnitude)
        .then(|| (mate - magnitude).unsigned_abs())
}

/// A stored score and its bound, whatever depth they came from.
pub(in crate::search) type Stored = (Score, Bound);

pub(in crate::search) type Read = (Stored, Hit);

impl<S: crate::search::Settings> Search<'_, S> {
    /// The move and the evaluation are useful at any depth, so they are returned even when the
    /// score is not. The stored score and its entry are held to the fifty-move checks but not to
    /// `depth`.
    pub(in crate::search) fn probe(
        &self,
        board: &Board,
        key: u64,
        depth: u32,
        ply: usize,
        alpha: Score,
        beta: Score,
    ) -> (Move, Option<Score>, Option<Score>, Option<Read>) {
        let Some(hit) = self.tt.probe(key) else {
            return (Move::NULL, None, None, None);
        };
        let eval = hit.eval.map(score::eval_from_table);
        // The stored search may have looked past the point where the fifty-move draw now comes.
        let clock = board.halfmove_clock();
        if clock >= CUTOFF_CLOCK || u32::from(clock) + line_plies(u32::from(hit.depth)) >= 100 {
            return (hit.mv, None, eval, None);
        }
        let (Some(score), Some(written)) = (hit.score.read(ply), hit.score.read(0)) else {
            return (hit.mv, None, eval, None);
        };
        // A mate that needs more half-moves than are left before the draw may be a draw by now,
        // however deep the search that found it. Only its move is used.
        if plies_to_mate(written).is_some_and(|plies| u32::from(clock) + plies >= 100) {
            return (hit.mv, None, eval, None);
        }
        let stored = Some(((score, hit.bound), hit));
        if u32::from(hit.depth) < depth {
            return (hit.mv, None, eval, stored);
        }
        let cutoff = match hit.bound {
            Bound::Exact => true,
            Bound::Lower => score >= beta,
            Bound::Upper => score <= alpha,
        };
        (hit.mv, cutoff.then_some(score), eval, stored)
    }
}

impl<S: crate::search::Settings> Search<'_, S> {
    /// `eval` must be the static evaluation before any correction, because the correction may have
    /// changed by the time it is read back.
    #[allow(
        clippy::too_many_arguments,
        reason = "all of these are the node's own values"
    )]
    pub(super) fn store(
        &mut self,
        key: u64,
        ply: usize,
        depth: u32,
        best: Score,
        mv: Move,
        bound: Bound,
        eval: Option<Score>,
    ) {
        // With a move left out, the score is not the score of this position, and nothing in the
        // entry would show that.
        if !self.excluded[ply].is_null() {
            return;
        }
        // A stopped node returns `ABORTED`, which is not a score, so it must never be stored.
        debug_assert!(!self.run.aborted, "a store after the stop");
        let stored_depth = depth.min(u32::from(u8::MAX)) as u8;
        // At depth 0 only the move is kept, with a score that no probe will use.
        let (score, stored_bound) = if stored_depth == 0 {
            (StoredScore::MOVE_ONLY, Bound::Lower)
        } else {
            (StoredScore::at(best, ply), bound)
        };
        self.tt.store_with_eval(
            key,
            mv,
            score,
            stored_depth,
            stored_bound,
            eval.map(score::value),
        );
    }
}

impl<S: crate::search::Settings> Search<'_, S> {
    /// Stored at depth 0 and never as exact. Close to the fifty-move draw a line of quiet replies
    /// to check can reach it, so then only the move is kept.
    #[allow(
        clippy::too_many_arguments,
        reason = "all of these are the node's own values"
    )]
    pub(in crate::search) fn store_quiescence(
        &self,
        board: &Board,
        key: u64,
        ply: usize,
        best: Score,
        mv: Move,
        beta: Score,
        eval: Option<Score>,
    ) {
        debug_assert!(!self.run.aborted, "a store after the stop");
        let bound = if best >= beta {
            Bound::Lower
        } else {
            Bound::Upper
        };
        let score = if board.halfmove_clock() >= CUTOFF_CLOCK {
            StoredScore::MOVE_ONLY
        } else {
            StoredScore::at(best, ply)
        };
        self.tt
            .store_with_eval(key, mv, score, 0, bound, eval.map(score::value));
    }
}

pub(super) enum Lookup {
    Cutoff(NodeValue),
    Search(Found),
}

/// `hit` is the whole entry that `stored` was read from.
pub(super) struct Found {
    pub(super) tt_move: Move,
    pub(super) limits: TableLimits,
    pub(super) eval: Option<Score>,
    pub(super) stored: Option<Stored>,
    pub(super) hit: Option<(Hit, NoMoveLeftOut)>,
}

impl<S: crate::search::Settings> Search<'_, S> {
    /// The order matters. A repetition and the nearest possible mate narrow the window first, then
    /// the transposition table is asked, and the tablebases last, because a probe is slow.
    pub(super) fn lookup(
        &mut self,
        board: &Board,
        key: u64,
        depth: u32,
        ply: usize,
        alpha: &mut Score,
        beta: &mut Score,
    ) -> Lookup {
        // With a move left out, the answer in the table, in the tablebases or from a repetition may
        // depend on that very move, so none of them is asked.
        let Some(complete) = self.no_move_left_out(ply) else {
            return Lookup::Search(Found {
                tt_move: Move::NULL,
                limits: TableLimits::none(),
                eval: None,
                stored: None,
                hit: None,
            });
        };
        // The side to move can force a repetition, so the node is worth at least a draw. A stored
        // score may come from a game where it could not, so it must not end the node.
        let repeats = ply > 0 && *alpha < DRAW && board.has_upcoming_repetition();
        if repeats {
            if DRAW >= *beta {
                return Lookup::Cutoff(complete.exit(DRAW).before_the_tablebases());
            }
            (*alpha, *beta) = narrowed(*alpha, *beta, DRAW, INFINITE);
        }
        (*alpha, *beta) = match mate_window(ply, *alpha, *beta) {
            Ok(window) => window,
            Err(score) => return Lookup::Cutoff(complete.exit(score).before_the_tablebases()),
        };
        let (alpha, beta) = (*alpha, *beta);
        let (tt_move, cutoff, eval, stored) = self.probe(board, key, depth, ply, alpha, beta);
        if let Some(score) = cutoff.filter(|_| !repeats) {
            return Lookup::Cutoff(complete.exit(score).before_the_tablebases());
        }
        // After the transposition table, so that a hit there saves the slower probe, and before the
        // static evaluation, which means nothing once the tablebases have answered.
        match self.tablebase(board, key, depth, ply, alpha, beta, tt_move) {
            Ok(limits) => Lookup::Search(Found {
                tt_move,
                limits,
                eval,
                stored: stored.filter(|_| !repeats).map(|(stored, _)| stored),
                hit: stored.filter(|_| !repeats).map(|(_, hit)| (hit, complete)),
            }),
            Err(score) => Lookup::Cutoff(complete.exit(score).answered_by_the_tablebases()),
        }
    }
}

impl<S: crate::search::Settings> Search<'_, S> {
    /// `Err` holds the node's value when the tablebases settle it. `Ok` holds the lowest and
    /// highest value it can have, which are limits only at a PV node.
    #[allow(
        clippy::too_many_arguments,
        reason = "passing these as separate values measured 0.21% faster than grouping them in a shared type"
    )]
    fn tablebase(
        &mut self,
        board: &Board,
        key: u64,
        depth: u32,
        ply: usize,
        alpha: Score,
        beta: Score,
        tt_move: Move,
    ) -> Result<TableLimits, Score> {
        let open = TableLimits::none();
        let Some(tables) = self.probing else {
            return Ok(open);
        };
        // Tablebases assume a fifty-move count of zero, so they are asked only right after a
        // capture or a pawn move.
        if board.halfmove_clock() != 0 || !tables.covers(board) {
            return Ok(open);
        }
        let Some(wdl) = tables.probe_wdl(board) else {
            return Ok(open);
        };
        let (score, bound) = match wdl {
            Wdl::Win => (score::tb_win_in(ply), Bound::Lower),
            Wdl::Loss => (score::tb_loss_in(ply), Bound::Upper),
            Wdl::Draw => (DRAW, Bound::Exact),
        };
        let cuts = match bound {
            Bound::Exact => true,
            Bound::Lower => score >= beta,
            Bound::Upper => score <= alpha,
        };
        if cuts {
            // Keep the stored move, so that a later visit that does not cut still tries it first. A
            // draw stays a draw at any fifty-move count, so it can be stored at full depth.
            let held = if bound == Bound::Exact {
                depth
            } else {
                TABLE_DEPTH
            };
            self.store(key, ply, held, score, tt_move, bound, None);
            return Err(score);
        }
        // A win here may still hide a quicker mate, so the node is searched on with the tablebase
        // result as a limit.
        Ok(match bound {
            _ if score::is_null_window(alpha, beta) => open,
            Bound::Lower => TableLimits::at_least(score),
            _ => TableLimits::at_most(score),
        })
    }
}

/// No line from here can be better than mating next move or worse than being mated now. `Err` holds
/// that limit when it already answers the window.
pub(super) fn mate_window(ply: usize, alpha: Score, beta: Score) -> Result<(Score, Score), Score> {
    let (worst, best) = (mated_in(ply), score::mate_in(ply + 1));
    if worst >= beta {
        return Err(worst);
    }
    if best <= alpha {
        return Err(best);
    }
    Ok(narrowed(alpha, beta, worst, best))
}

/// An open window must never be left one point wide, because a node's kind is read from its width.
pub(super) fn narrowed(alpha: Score, beta: Score, worst: Score, best: Score) -> (Score, Score) {
    let (low, high) = (alpha.max(worst), beta.min(best));
    if high > score::above(low) || beta <= score::above(alpha) {
        (low, high)
    } else {
        (alpha, beta)
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    #[kani::proof]
    fn narrowing_keeps_an_open_window_open_and_widens_none() {
        let (alpha, beta): (Score, Score) = (kani::any(), kani::any());
        let (worst, best): (Score, Score) = (kani::any(), kani::any());
        let scores = -INFINITE..=INFINITE;
        kani::assume(scores.contains(&alpha) && scores.contains(&beta) && alpha < beta);
        kani::assume(scores.contains(&worst) && scores.contains(&best) && worst < best);
        let unanswered = worst < beta && alpha < best;
        kani::assume(unanswered);
        let (low, high) = narrowed(alpha, beta, worst, best);
        assert!(alpha <= low && low < high && high <= beta);
        let open = beta > score::above(alpha);
        assert!(open == (high > score::above(low)));
        let limits = (alpha.max(worst), beta.min(best));
        assert!((low, high) == limits || (low, high) == (alpha, beta));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use cadence_core::{generate_legal, parse_uci};

    use super::*;
    use crate::position::Position;
    use crate::transposition_table::Table;

    #[test]
    fn a_draw_that_cannot_raise_alpha_leaves_the_mate_limits_in_force() {
        let fen = "7k/8/8/8/8/3Q4/8/K7 w - - 0 60";
        let mut board = Position::new(Board::from_fen(fen).expect("a legal FEN"));
        let line = ["a1a2", "h8g8", "a2a1"];
        for uci in line {
            let m = parse_uci(&generate_legal(&board), uci).expect("a legal move");
            board.make_move(m);
        }
        assert!(board.has_upcoming_repetition(), "nothing to repeat");
        let ply = line.len();
        let ask = |beta: Score| {
            let stop = AtomicBool::new(false);
            let tt = Table::new(1).expect("a one mebibyte table");
            let mut search = Search::new(&stop, &tt);
            let (mut low, mut high) = (-INFINITE, beta);
            match search.lookup(&board, board.key(), 1, ply, &mut low, &mut high) {
                Lookup::Search(_) => Ok((low, high)),
                Lookup::Cutoff(answer) => Err(answer.score()),
            }
        };
        let (mated, mating) = (mated_in(ply), score::mate_in(ply + 1));
        let (one, two) = (score::points(1), score::points(2));
        assert_eq!(ask(INFINITE), Ok((DRAW, mating)));
        assert_eq!(ask(two), Ok((DRAW, two)));
        assert_eq!(ask(one), Ok((mated, one)));
        assert_eq!(ask(mated), Err(DRAW));
    }
}
