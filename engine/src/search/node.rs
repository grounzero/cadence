// SPDX-License-Identifier: GPL-3.0-or-later

//! A node's preamble and move loop. The table reads, the null move, `ProbCut` and the late-move
//! search are child modules, which call `negamax` back.

use cadence_core::position::Board;
use cadence_core::{
    Colour, MAX_MOVES, MAX_PLY, Move, MoveList, generate_legal, has_legal_move, is_legal,
};

#[cfg(debug_assertions)]
use super::Call;
use super::depth::{
    asks_singular, child_depth, counted, extension, granted, iir_reduction, line_plies,
    losing_capture, move_history, reduction, within_reach,
};
use super::pruning::{futile_node, lmp_index, margin_eval, pass_refused};
use super::{
    Expected, Heuristics, NODE_PUBLISH_INTERVAL, Search, Via, bound_for, order_first,
    remember_killer,
};
use crate::continuation_history::{self, Frame, OFFSETS};
use crate::correction_history::CorrectionKeys;
use crate::picker::{Picker, Tables};
use crate::position::Position;
use crate::score::{self, ABORTED, DRAW, INFINITE, Score, TB_WIN_IN_MAX_PLY, mated_in};
use crate::transposition_table::Bound;
use lookup::Lookup;

mod late_move;
mod lookup;
mod null_move;
mod probcut;
mod singular;

/// Once a line from a node can reach the fifty-move draw, which the key does not carry, its entry
/// is stored at depth 0, where no probe cuts with the score, and only its move is used.
fn stored_depth(board: &Board, depth: u32) -> u32 {
    if u32::from(board.halfmove_clock()) + line_plies(depth) >= 100 {
        0
    } else {
        depth
    }
}

impl<S: crate::search::Settings> Search<'_, S> {
    #[must_use]
    pub fn node(&mut self, board: &mut Position, depth: u32, ply: usize) -> Score {
        self.node_window(board, depth, ply, -INFINITE, INFINITE)
    }

    /// A null window is asked as one of the root's later moves would be.
    #[must_use]
    pub fn node_window(
        &mut self,
        board: &mut Position,
        depth: u32,
        ply: usize,
        alpha: Score,
        beta: Score,
    ) -> Score {
        let kind = Expected::Pv.child(if beta > score::above(alpha) {
            Via::First
        } else {
            Via::Null
        });
        self.node_expected(board, depth, ply, alpha, beta, kind)
    }

    /// `kind` must agree with the window: PV exactly where it is open.
    #[must_use]
    pub fn node_expected(
        &mut self,
        board: &mut Position,
        depth: u32,
        ply: usize,
        alpha: Score,
        beta: Score,
        kind: Expected,
    ) -> Score {
        // So the extension caps read this depth, not what the last iteration left, and no frame,
        // count or exclusion is read from an earlier run.
        self.root_depth = depth;
        self.extensions.fill(0);
        self.reach.fill(u32::MAX);
        self.excluded.fill(Move::NULL);
        self.heuristics.frames.fill(None);
        self.choose_tunables(board);
        self.negamax(board, depth, ply, alpha, beta, kind)
    }

    /// Fail-soft. After an abort the value means nothing, and every caller discards it.
    #[allow(
        clippy::too_many_lines,
        reason = "the move loop reads a dozen of the preamble's locals, and passing them separately measured faster than a shared node type (pull request 233 timing, 2026-11-08)"
    )]
    pub(super) fn negamax(
        &mut self,
        board: &mut Position,
        depth: u32,
        ply: usize,
        mut alpha: Score,
        mut beta: Score,
        kind: Expected,
    ) -> Score {
        // First, so a call that returns early is checked too.
        self.expect(ply, depth, kind, alpha, beta);
        // The quiescence search counts this node.
        if depth == 0 {
            return self.quiesce(board, ply, alpha, beta);
        }
        self.visit(ply);
        self.table.clear(ply);
        // At every node, so that `nodes N` stops at N and not at N plus a subtree.
        if self.out_of_time() {
            return ABORTED;
        }

        if board.is_repetition() || board.is_insufficient_material() {
            return DRAW;
        }

        // Above the sort, where the first read past the arrays would be; release has only a bounds
        // check.
        if ply >= MAX_PLY {
            return self.last_ply(board, ply);
        }
        // Before any child, the null move's and the capture probe's among them.
        self.reach[ply] = self.reach_at(ply, depth);

        // Before generation: that saving is most of what the table is for.
        let key = board.key();
        let found = match self.lookup(board, key, depth, ply, &mut alpha, &mut beta) {
            Lookup::Search(found) => found,
            Lookup::Cutoff(score) => return score,
        };

        // Written even if unread here: a rule at `p + 2` compares against it.
        let in_check = board.in_check();
        let keys = CorrectionKeys::of(board);
        // Before any move is made: the correction row and the history rows below are the mover's.
        let us = board.side_to_move();
        let raw_eval = self.corrected_eval(board, ply, in_check, &keys, us, found.eval);
        // A copy whose margins read the table takes its score where its bound beats the static
        // evaluation, and play's margins take none. The row keeps the static one.
        let margins = found.stored.filter(|_| S::TABLE_MARGINS);
        let eval = margin_eval(self.heuristics.evals[ply], margins);

        // Above the null move: below it the rule would be nothing but its own error case. The
        // excluded node asks whether another move holds, which no margin can answer for it.
        if self.excluded[ply].is_null()
            && let Some(bound) = self.reverse_futility(board, depth, eval, alpha, beta)
        {
            return unless_stalemate(board, bound);
        }

        let refused = pass_refused(found.stored, beta);
        if let Some(score) = self.null_move(board, depth, ply, alpha, beta, refused) {
            return unless_stalemate(board, score);
        }

        // Last in the preamble: the static readings run first and the null move's pass after
        // them, and this is the one rule that trusts a reduced search of a real move.
        if let Some(score) = self.probcut(board, depth, ply, alpha, beta, kind) {
            return score;
        }

        // The node's own window, read before the loop raises `alpha`.
        let pv = beta > score::above(alpha);
        // Last above the move loop, so the margins, the count and every child read the shortened
        // depth.
        let depth = self.iir_depth(depth, ply, pv, in_check, found.tt_move);
        // A shortened node is stored at the shortened depth, so its lines keep to that.
        self.reach[ply] = self.reach[ply].min(depth.saturating_add(self.extensions[ply]));

        // A legal stored move is searched before the rest are generated, and rules out mate and
        // stalemate. Without one the list is made here, where the mate check needs it.
        let stored = if S::STORED_FIRST && is_legal(board, found.tt_move) {
            found.tt_move
        } else {
            Move::NULL
        };
        self.stats.stored_first.add_if(!stored.is_null());
        let mut legal = MoveList::new();
        if stored.is_null() {
            legal = generate_legal(board);
            if legal.is_empty() {
                return if in_check { mated_in(ply) } else { DRAW };
            }
        }
        // After the mate check: mate on the hundredth half-move is mate.
        if board.halfmove_clock() >= 100 {
            return DRAW;
        }
        // Before the stored move is searched, which it may extend, and before the sort, whose row
        // at this ply the verification's own picker takes first.
        let listed = !stored.is_null() || legal.contains(found.tt_move);
        let hit = found.hit.filter(|_| listed);
        let window = (beta, found.bounds.1);
        let singular = match self.singular_verdict(board, hit, depth, ply, kind, window) {
            Ok(singular) => singular,
            Err(score) => return score,
        };

        // At the ninety-ninth half-move every quiet move but a pawn's draws, so neither the margin
        // nor the count gives one up there.
        let clock_open = board.halfmove_clock() < 99;
        // Below the null move, unlike the other margin tests: nothing between writes what it reads,
        // so the placement saves the test at every node the null move cuts. An open window refuses
        // it, as it refuses every other margin rule.
        let futile = !pv && clock_open && futile_node(&self.tunables, eval, depth, alpha);
        self.stats.futility_nodes.add_if(futile);

        let original_alpha = alpha;
        // A table's floor raises alpha only where the window stays open, since the node's kind reads
        // its width; `within` still holds the value to the floor.
        if found.bounds.0 < score::below(beta) {
            alpha = alpha.max(found.bounds.0);
        }
        let mut best = -INFINITE;
        let mut best_move = Move::NULL;
        // Written at one site above `make_move`, so every rule giving a move up is excluded unasked.
        let mut searched = Searched::default();
        let cut = !stored.is_null() && {
            searched.set(0);
            self.make(board, ply, stored);
            let ext = self.extend(board, board.in_check(), singular, ply);
            let child = child_depth(depth, ext);
            let score = self.own_window(board, child, ply, alpha, beta, kind, Via::First);
            board.unmake_move(stored);
            let Some(score) = score else {
                return ABORTED;
            };
            best = score;
            best_move = stored;
            let raised = score > alpha;
            if raised {
                alpha = score;
                if beta > score::above(original_alpha) {
                    self.table.update(ply, stored);
                }
            }
            raised && alpha >= beta
        };
        if cut {
            self.stats.stored_first_cutoffs.add_one();
            remember_killer(&mut self.heuristics.killers[ply], stored);
            // The stored move is the whole list a cut on it leaves.
            self.remember_history(board, ply, &[stored], 0, &searched, depth);
        } else {
            if !stored.is_null() {
                legal = generate_legal(board);
            }
            // The rest are keyed by the history as the stored move's search left it.
            let first = if S::STORED_FIRST {
                stored
            } else {
                found.tt_move
            };
            let (killers, mut picker, contexts) = self.order(board, &mut legal, first, ply);

            // Beside the margin, not above it: they overlap on 43% of one population, and whichever
            // is asked first keeps the moves it takes.
            let give_up = lmp_index(&self.tunables, in_check, pv, depth, legal.len(), alpha)
                .filter(|_| clock_open);
            self.stats.lmp_nodes.add_if(give_up.is_some());

            while let Some((m, i, quiet_index)) =
                picker.next(board, &mut legal, &mut self.slots[ply], || {
                    self.heuristics.quiet_tables(us, contexts)
                })
            {
                // Searched above, and the first: no rule below skips or reduces the first move.
                if i == 0 && !stored.is_null() {
                    continue;
                }
                // While every move searched so far loses to a mate or a table, none is given up,
                // since fail-soft would return that loss as the node's.
                let lost = best <= -TB_WIN_IN_MAX_PLY;
                // Before the move is made, which is the whole saving; above the reduction, which
                // never sees a move given up.
                if m == self.excluded[ply]
                    || (!lost
                        && (self.futile(board, futile, m, i)
                            || self.given_up(board, give_up, m, killers, quiet_index)))
                {
                    continue;
                }
                searched.set(i);
                let losing = losing_capture(m, i, picker.lost());
                self.make(board, ply, m);
                // Free after `make_move`, and also the reduction's check exemption.
                let gives_check = board.in_check();
                let ext = self.extend(board, gives_check, singular && m == found.tt_move, ply);
                let child = child_depth(depth, ext);
                // The first move gets the node's own window; every later one is asked the
                // null-window question first.
                let mut score = if i == 0 {
                    self.own_window(board, child, ply, alpha, beta, kind, Via::First)
                } else {
                    // The index decides whether to reduce, the history score by how much.
                    let base = reduction(
                        &self.tunables,
                        in_check,
                        gives_check,
                        m,
                        losing,
                        killers,
                        depth,
                        i,
                    );
                    self.count_lmr_losing_capture(base, m);
                    let history = move_history(m, self.heuristics.history.get(us, m));
                    self.late_move(board, child, base, history, ply, alpha, pv, kind)
                };
                // None at or above beta, which is the bound already returned, and none at a
                // null-window node.
                if i > 0 && score.is_some_and(|s| s > alpha && s < beta) {
                    score = self.own_window(board, child, ply, alpha, beta, kind, Via::Open);
                }
                board.unmake_move(m);
                let Some(score) = score else {
                    return ABORTED;
                };
                if score > best {
                    best = score;
                    best_move = m;
                    if score > alpha {
                        alpha = score;
                        // At a null window a raise is a cutoff, so the parent fails low and never
                        // copies this row.
                        if beta > score::above(original_alpha) {
                            self.table.update(ply, m);
                        }
                        if alpha >= beta {
                            remember_killer(&mut self.heuristics.killers[ply], m);
                            // A move the margin or the count gave up was never played, so it is
                            // passed over rather than debited.
                            self.remember_history(
                                board,
                                ply,
                                legal.as_slice(),
                                i,
                                &searched,
                                depth,
                            );
                            break;
                        }
                    }
                }
            }
        }
        // A value the table's floor or ceiling set is stored as the table's own result is.
        let tabled = best < found.bounds.0 || best > found.bounds.1;
        // Fail-soft, so the bound follows the value, not the window it was found in. Nothing an
        // aborted search computed is stored: the loop returns before this.
        let (best, bound) = within(best, original_alpha, beta, found.bounds);
        let depth_stored = if tabled {
            lookup::TABLE_DEPTH
        } else {
            stored_depth(board, depth)
        };
        self.store(key, ply, depth_stored, best, best_move, bound, raw_eval);
        self.remember_correction(&keys, us, ply, best, best_move, bound, depth);
        best
    }

    fn order(
        &mut self,
        board: &Board,
        legal: &mut MoveList,
        tt_move: Move,
        ply: usize,
    ) -> ([Move; 2], Picker, [Frame; OFFSETS.len()]) {
        let ordered = usize::from(order_first(legal, tt_move));
        let killers = self.heuristics.killers[ply];
        // The frames above this ply, which no child's move rewrites.
        let contexts = OFFSETS
            .map(|offset| continuation_history::context(&self.heuristics.frames, ply, offset));
        for context in contexts {
            self.stats.continuation_absent.add_if(context.is_none());
        }
        let picker = Picker::new(board, legal, ordered, killers, &mut self.slots[ply]);
        (killers, picker, contexts)
    }

    /// Counts the node, in both searches, and publishes the count on its interval.
    #[inline]
    pub(super) fn visit(&mut self, ply: usize) {
        self.run.nodes += 1;
        self.run.seldepth = self.run.seldepth.max(ply);
        if self.run.nodes & (NODE_PUBLISH_INTERVAL - 1) == 0 {
            self.publish_nodes();
        }
    }

    /// Every descent into `negamax` makes its move here, so a child's frames are its path's.
    pub(super) fn make(&mut self, board: &mut Position, ply: usize, m: Move) {
        self.heuristics.frames[ply] = continuation_history::frame(board, m);
        #[cfg(debug_assertions)]
        {
            self.moved[ply] = m;
        }
        // The child probes its bucket first, so its read starts before the accumulator's update.
        let tt = self.tt;
        board.make_move_then(m, |key| tt.touch(key));
    }

    /// A check or a singular table move takes one ply, never two, held where the set asks to the
    /// root's headroom and to the room every node above leaves. The bound on checks from far ahead
    /// binds the check alone, and the child's count is written here, after the move is made on
    /// `board`, for its searches.
    pub(super) fn extend(&mut self, board: &Board, check: bool, singular: bool, ply: usize) -> i32 {
        let taken = self.extensions[ply];
        let checked = extension(board, check, ply + 1, self.root_depth);
        let singular = singular && within_reach(ply + 1, self.root_depth);
        let asked = checked.max(u32::from(singular)).cast_signed();
        let ext = if asks_singular(&self.tunables) {
            let room = i32::try_from(self.reach[ply].saturating_sub(taken)).unwrap_or(i32::MAX);
            granted(asked, taken, self.root_depth).min(room)
        } else {
            asked
        };
        self.stats
            .singular_extensions
            .add_if(singular && checked == 0 && ext > 0);
        self.extensions[ply + 1] = counted(taken, ext);
        ext
    }

    /// The most extensions a line may hold below a node of `depth` at `ply`: its depth beyond the
    /// count that reached it, or less where a node above it allows less.
    pub(super) fn reach_at(&self, ply: usize, depth: u32) -> u32 {
        let own = depth.saturating_add(self.extensions[ply]);
        ply.checked_sub(1)
            .map_or(own, |above| own.min(self.reach[above]))
    }

    /// A method so the counter is written where the rule runs. The excluded node has no table move,
    /// and its depth is already halved.
    fn iir_depth(
        &mut self,
        depth: u32,
        ply: usize,
        pv: bool,
        in_check: bool,
        tt_move: Move,
    ) -> u32 {
        if !self.excluded[ply].is_null() {
            return depth;
        }
        let known = tt_move != Move::NULL;
        let r = iir_reduction(&self.tunables, depth, pv, in_check, known, self.iir_plies);
        self.stats.iir_nodes.add_if(r > 0);
        depth - r
    }

    /// Checked against the window in a debug build, and recorded there once a gate asks.
    pub(super) fn expect(
        &mut self,
        ply: usize,
        depth: u32,
        kind: Expected,
        alpha: Score,
        beta: Score,
    ) {
        debug_assert_eq!(
            kind == Expected::Pv,
            beta > score::above(alpha),
            "ply {ply} depth {depth}: {kind:?}"
        );
        #[cfg(debug_assertions)]
        {
            let asked = self.asked.take();
            // Read, not indexed: a gate calls past the ply bound, and the call returns there.
            let extensions = self.extensions.get(ply).copied().unwrap_or(0);
            let moved = ply
                .checked_sub(1)
                .and_then(|up| self.moved.get(up).copied())
                .unwrap_or(Move::NULL);
            if let Some(calls) = &mut self.calls {
                calls.push(Call {
                    ply,
                    depth,
                    asked,
                    kind,
                    open: beta > score::above(alpha),
                    moved,
                    extensions,
                    verifying: self.verifying,
                });
            }
        }
    }

    /// [`Expected::child`], and in a debug build the call it is passed to records how it was
    /// derived.
    pub(super) fn derive(&mut self, parent: Expected, via: Via) -> Expected {
        #[cfg(debug_assertions)]
        {
            self.asked = Some((parent, via));
        }
        parent.child(via)
    }

    /// The child searched with the node's own window, as the first move is and a later one that
    /// beat alpha is again.
    #[allow(
        clippy::too_many_arguments,
        reason = "passing these separately measured +0.21% faster than a shared node type (pull request 233 timing, 2026-11-08)"
    )]
    #[inline(always)]
    fn own_window(
        &mut self,
        board: &mut Position,
        child: u32,
        ply: usize,
        alpha: Score,
        beta: Score,
        kind: Expected,
        via: Via,
    ) -> Option<Score> {
        let derived = self.derive(kind, via);
        self.child(board, child, ply, alpha, beta, derived)
    }

    /// A child's score from this node's side, searched over this node's `alpha` to `beta`, or
    /// nothing once the search has stopped. The one way a move's score is read from its child.
    #[inline(always)]
    pub(super) fn child(
        &mut self,
        board: &mut Position,
        depth: u32,
        ply: usize,
        alpha: Score,
        beta: Score,
        kind: Expected,
    ) -> Option<Score> {
        let score = -self.negamax(board, depth, ply + 1, -beta, -alpha, kind);
        (!self.run.aborted).then_some(score)
    }
}

/// Which of a node's moves it searched, one bit per index into its own list.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Searched([u64; MAX_MOVES / 64]);

impl Searched {
    /// Indexes rather than saturates, so an index past any list is a bounds failure, not a lost bit.
    pub(super) fn set(&mut self, index: usize) {
        self.0[index / 64] |= 1 << (index % 64);
    }

    pub(super) fn contains(&self, index: usize) -> bool {
        self.0[index / 64] & (1 << (index % 64)) != 0
    }
}

impl Heuristics {
    /// The quiet moves' keys as the history stands when the picker reaches them.
    fn quiet_tables(&self, us: Colour, contexts: [Frame; OFFSETS.len()]) -> Tables<'_> {
        Tables {
            butterfly: self.history.side(us),
            continuation: contexts.map(|context| context.map(|c| self.conthist.row(c))),
        }
    }
}

/// A table's floor or ceiling the moves did not pass is the node's value, held with the bound the
/// probe gave it; fail-soft otherwise, so the bound follows the value.
fn within(best: Score, original_alpha: Score, beta: Score, tb: (Score, Score)) -> (Score, Bound) {
    if best < tb.0 {
        (tb.0, Bound::Lower)
    } else if best > tb.1 {
        (tb.1, Bound::Upper)
    } else {
        (best, bound_for(best, original_alpha, beta))
    }
}

/// A cut at a stalemate overstates it only by returning more than a draw, since a lower bound at or
/// below the draw score still holds there; so the two cuts before generation ask only then.
#[inline]
fn unless_stalemate(board: &Board, value: Score) -> Score {
    if value <= DRAW || has_legal_move(board) {
        value
    } else {
        DRAW
    }
}

#[cfg(test)]
mod tests;
