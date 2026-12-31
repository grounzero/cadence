// SPDX-License-Identifier: GPL-3.0-or-later

//! The quiescence search plays out captures, or every reply to a check, so that no position is
//! judged in the middle of an exchange. It stores its results at depth 0, and never as exact.

use cadence_core::position::Board;
use cadence_core::{MAX_PLY, Move, PieceType, generate_legal, generate_noisy, has_legal_move};

use super::Search;
use super::pruning::margin_eval;
use crate::correction_history::CorrectionKeys;
use crate::picker;
use crate::position::Position;
use crate::score::{self, ABORTED, DRAW, INFINITE, Score, mated_in};
use crate::static_exchange;
use crate::transposition_table::Bound;
use crate::tune::Tunable;

impl<S: crate::search::Settings> Search<'_, S> {
    fn loses_too_much(&self, board: &Position, m: Move) -> bool {
        !static_exchange::see_ge(board, m, self.tunables.get(Tunable::QuiescenceSeeMargin))
    }

    /// The arrays kept for each ply end here, so the position is scored without making another
    /// move. Mate and stalemate must be checked first, because the evaluation cannot see either.
    pub(super) fn last_ply(&mut self, board: &Position, ply: usize) -> Score {
        if !has_legal_move(board) {
            return if board.in_check() {
                mated_in(ply)
            } else {
                DRAW
            };
        }
        if board.halfmove_clock() >= 100 {
            return DRAW;
        }
        self.static_eval(board)
    }

    /// Read every child's score through this. It turns the score round to this side's view, and
    /// gives nothing once the search has been stopped, so that a meaningless score cannot be used.
    #[inline(always)]
    pub(super) fn quiescence_child(
        &mut self,
        board: &mut Position,
        ply: usize,
        alpha: Score,
        beta: Score,
    ) -> Option<Score> {
        let score = -self.quiesce(board, ply + 1, -beta, -alpha);
        (!self.run.aborted).then_some(score)
    }

    /// Only a side that is not in check may stand pat, that is, keep the static evaluation instead
    /// of making a move.
    pub(super) fn quiesce(
        &mut self,
        board: &mut Position,
        ply: usize,
        mut alpha: Score,
        beta: Score,
    ) -> Score {
        self.visit(ply);
        self.table.clear(ply);
        if self.out_of_time() {
            return ABORTED;
        }
        if board.is_repetition() || board.is_insufficient_material() {
            return DRAW;
        }
        if ply >= MAX_PLY {
            return self.last_ply(board, ply);
        }

        // Must come before the static evaluation, so that a hit saves the cost of it. A PV node
        // never returns the stored score here, although it may in the main search.
        let key = board.key();
        let pv = beta > score::above(alpha);
        let (tt_move, cutoff, stored, read) = self.probe(board, key, 0, ply, alpha, beta);
        if let Some(score) = cutoff.filter(|_| !pv) {
            self.stats.quiescence_table_cutoffs.add_one();
            return score;
        }

        let in_check = board.in_check();
        let (moves, mut best, eval) = if in_check {
            let mut evasions = generate_legal(board);
            if evasions.is_empty() {
                return mated_in(ply);
            }
            // Must come after the mate check: checkmate on the hundredth half-move is still
            // checkmate.
            if board.halfmove_clock() >= 100 {
                return DRAW;
            }
            // Quiet replies are not ordered by killers or history; whether that would help has not
            // been measured.
            let generated_first = evasions.as_slice()[0];
            let noisy = evasions.iter().filter(|m| m.is_noisy()).count();
            self.stats.evasion_exchanges.add(noisy as u64);
            picker::sort_evasions(board, &mut evasions);
            // The tests count how often the sort changes the first move, because the first move is
            // the one most likely to cause a cutoff.
            self.stats.evasion_lists.add_one();
            if evasions.as_slice()[0] != generated_first {
                self.stats.evasion_lists_reordered.add_one();
            }
            (evasions, -INFINITE, None)
        } else {
            if board.halfmove_clock() >= 100 {
                return DRAW;
            }
            let correction = self
                .heuristics
                .corrhist
                .correction(&CorrectionKeys::of(board), board.side_to_move());
            self.stats.corrhist_applied.add_if(correction != 0);
            let raw = match stored {
                Some(eval) => self.table_eval(board, eval),
                None => self.static_eval(board),
            };
            let corrected = score::corrected_by(raw, correction);
            let stand_pat = stand_pat_from(board, corrected, read.map(|(found, _)| found));
            if stand_pat >= beta {
                // Without this check a stalemate would be scored as if the game went on.
                if !has_legal_move(board) {
                    return DRAW;
                }
                let value = if S::SOFT_STAND_PAT { stand_pat } else { beta };
                self.store_quiescence(board, key, ply, value, tt_move, beta, Some(raw));
                return value;
            }
            if stand_pat > alpha {
                alpha = stand_pat;
            }
            let mut noisy = generate_noisy(board);
            // Asking whether any move is legal is slow, and it can only be false if there is no
            // capture either.
            if noisy.is_empty() && !has_legal_move(board) {
                return DRAW;
            }
            picker::sort_noisy(board, &mut noisy);
            (noisy, stand_pat, Some(raw))
        };

        let mut best_move = Move::NULL;
        for m in moves.iter() {
            self.stats.quiescence_exchanges.add_if(!in_check);
            // Never skip a reply to a check: any of them might be the only one that saves the game.
            if !in_check && self.loses_too_much(board, m) {
                continue;
            }
            let tt = self.tt;
            board.make_move_then(m, |key| tt.touch(key));
            let score = self.quiescence_child(board, ply, alpha, beta);
            board.unmake_move(m);
            let Some(score) = score else {
                return ABORTED;
            };
            if score > best {
                best = score;
                if score > alpha {
                    alpha = score;
                    best_move = m;
                    if alpha >= beta {
                        break;
                    }
                }
            }
        }
        // If no move beat alpha, keep the stored move: it is still the best guess for next time.
        let mv = if best_move.is_null() {
            tt_move
        } else {
            best_move
        };
        self.store_quiescence(board, key, ply, best, mv, beta, eval);
        best
    }
}

fn stand_pat_from(board: &Board, corrected: Score, found: Option<(Score, Bound)>) -> Score {
    let better = margin_eval(Some(corrected), found);
    stand_pat_at(board, better.unwrap_or(corrected))
}

/// One half-move before the fifty-move draw, any quiet move but a pawn's ends the game as a draw.
/// Standing pat is then worth a draw, unless a pawn move is there to keep a better score alive.
fn stand_pat_at(board: &Board, stand_pat: Score) -> Score {
    if board.halfmove_clock() != 99 {
        return stand_pat;
    }
    let (mut pawn, mut piece) = (false, false);
    for m in generate_legal(board).iter().filter(|m| !m.is_capture()) {
        if board
            .piece_at(m.from_sq())
            .is_some_and(|p| p.piece_type() == PieceType::Pawn)
        {
            pawn = true;
        } else {
            piece = true;
        }
    }
    match (pawn, piece) {
        (true, true) => stand_pat.max(DRAW),
        (false, true) => DRAW,
        _ => stand_pat,
    }
}
