// SPDX-License-Identifier: GPL-3.0-or-later

//! Out of check only noisy moves, in check every evasion. The table is read before the stand pat
//! and written as a bound by beta at depth 0.

use cadence_core::{
    MAX_PLY, Move, MoveList, Piece, PieceType, generate_legal, generate_noisy, has_legal_move,
};

use super::Search;
use crate::corrhist::CorrectionKeys;
use crate::picker;
use crate::position::Position;
use crate::score::{ABORTED, DRAW, INFINITE, Score, mated_in};
use crate::see;
use crate::tune::Tunable;

/// Out of check, the noisy moves searched before the rest are given up: the sort put the likeliest
/// refutations first, and the stand pat bounds the node from below. Every evasion is searched.
const QUIESCENCE_MOVES: usize = 3;

/// What a capture must be able to add above its victim to lift the stand pat to alpha. Below it
/// the capture is given up unsearched.
const QUIESCENCE_FUTILITY: Score = 200;

/// A net's evaluation ran 1.7 to 2.4 times the exchange table's units where measured, so a net's
/// search values a victim at the upper end, which never undervalues a capture.
const NET_VICTIM_SCALE: (Score, Score) = (12, 5);

/// A capture whose victim, with the margin, cannot lift `base`, the stand pat, past alpha; a
/// promotion or a check never is. A futile one raises `best` to the most it could have scored,
/// so a node that fails low does not understate its bound.
fn futile(board: &Position, m: Move, base: Score, alpha: Score, best: &mut Score) -> bool {
    if m.promotion_piece().is_some() {
        return false;
    }
    let piece = board.piece_at(m.to_sq());
    let victim = if m.is_en_passant() {
        PieceType::Pawn
    } else {
        piece.map_or(PieceType::Pawn, Piece::piece_type)
    };
    let value = if board.scored_by_net() {
        see::value(victim) * NET_VICTIM_SCALE.0 / NET_VICTIM_SCALE.1
    } else {
        see::value(victim)
    };
    let most = base.saturating_add(value);
    if most > alpha || board.gives_check(m) {
        return false;
    }
    *best = (*best).max(most);
    true
}

impl<S: crate::search::Settings> Search<'_, S> {
    /// Whether a capture's exchange falls short of the margin this search reads.
    fn loses_too_much(&self, board: &Position, m: Move) -> bool {
        !see::see_ge(board, m, self.tunables.get(Tunable::QuiescenceSeeMargin))
    }

    /// The evasions in the order quiescence tries them, counting the exchanges the sort reads and
    /// whether it moved the head, which is what a cutoff here is bought with.
    fn order_evasions(&mut self, board: &Position, evasions: &mut MoveList) {
        // No killers and no history for the quiet evasions: whether they help is unmeasured.
        let generated_first = evasions.as_slice()[0];
        let noisy = evasions.iter().filter(|m| m.is_noisy()).count();
        self.stats.evasion_exchanges.add(noisy as u64);
        picker::sort_evasions(board, evasions);
        self.stats.evasion_lists.add_one();
        if evasions.as_slice()[0] != generated_first {
            self.stats.evasion_lists_reordered.add_one();
        }
    }

    /// Mate and stalemate as they are, then the fifty-move draw, and otherwise the static
    /// evaluation: the last ply the stack holds is scored without a move made.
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

    /// Stands pat only out of check: a side in check must answer it.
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

        // Before the stand pat, so a hit saves its evaluation too; a PV node takes no cutoff.
        let key = board.key();
        let pv = beta > alpha + 1;
        let (tt_move, cutoff, stored, _) = self.probe(board, key, 0, ply, alpha, beta);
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
            // After the mate check: a mate on the hundredth half-move is a mate.
            if board.halfmove_clock() >= 100 {
                return DRAW;
            }
            self.order_evasions(board, &mut evasions);
            (evasions, -INFINITE, None)
        } else {
            if board.halfmove_clock() >= 100 {
                return DRAW;
            }
            // Corrected as the main search's evaluation is, by all three keys and the side to move.
            let correction = self
                .heuristics
                .corrhist
                .correction(&CorrectionKeys::of(board), board.side_to_move());
            self.stats.corrhist_applied.add_if(correction != 0);
            let raw = match stored {
                Some(eval) => self.table_eval(board, eval),
                None => self.static_eval(board),
            };
            let stand_pat = raw + correction;
            if stand_pat >= beta {
                // A stand-pat cut on a stalemate would score it as the evaluation.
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
            // A position with no legal move has no noisy one, so only an empty list is asked.
            if noisy.is_empty() && !has_legal_move(board) {
                return DRAW;
            }
            picker::sort_noisy(board, &mut noisy);
            (noisy, stand_pat, Some(raw))
        };

        let mut best_move = Move::NULL;
        let mut searched = 0;
        let base = best.saturating_add(QUIESCENCE_FUTILITY);
        for m in moves.iter() {
            if !in_check && searched == QUIESCENCE_MOVES {
                break;
            }
            self.stats.quiescence_exchanges.add_if(!in_check);
            // Out of check only: in check every move answers the check.
            if !in_check
                && (self.loses_too_much(board, m) || futile(board, m, base, alpha, &mut best))
            {
                continue;
            }
            searched += 1;
            // As in the main search's `make`: the child's bucket is read before the accumulator.
            let tt = self.tt;
            board.make_move_then(m, |key| tt.touch(key));
            let score = -self.quiesce(board, ply + 1, -beta, -alpha);
            board.unmake_move(m);
            if self.run.aborted {
                return ABORTED;
            }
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
        // A node that raised nothing keeps the move the table already held.
        let mv = if best_move.is_null() {
            tt_move
        } else {
            best_move
        };
        self.store_quiescence(board, key, ply, best, mv, beta, eval);
        best
    }
}
