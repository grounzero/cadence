// SPDX-License-Identifier: GPL-3.0-or-later

//! The main search's node: the checks that can end it early, then its loop over the moves. The
//! modules below hold parts of it and call back into `negamax`.

use std::cmp::Ordering;

use cadence_core::position::Board;
use cadence_core::{
    Colour, MAX_MOVES, MAX_PLY, Move, MoveList, append_quiet, generate_legal, generate_noisy,
    has_legal_move, is_legal,
};

#[cfg(debug_assertions)]
use super::Call;
use super::depth::{
    asks_singular, child_depth, counted, extension, granted, iir_reduction, line_plies,
    losing_capture, move_history, reduction, within_reach,
};
use super::pruning::{SkipGate, futile_node, lmp_index, loss_allowed, margin_eval, pass_refused};
use super::{
    Expected, Heuristics, NODE_PUBLISH_INTERVAL, Search, Via, bound_for, order_first,
    remember_killer,
};
use crate::continuation_history::{self, Frame, OFFSETS};
use crate::correction_history::CorrectionKeys;
use crate::picker::{Picker, Tables};
use crate::position::Position;
use crate::score::{self, DRAW, INFINITE, Score, TB_WIN_IN_MAX_PLY, mated_in};
use crate::transposition_table::Bound;
use exit::{Exit, NodeValue};
use lookup::{Lookup, narrowed};

mod exit;
mod late_move;
mod lookup;
mod null_move;
mod probcut;
mod singular;

/// The table does not know the fifty-move count, so a score found close to that draw may be wrong
/// the next time the position comes up. Storing it at depth 0 keeps the move for later but stops
/// the score from being used.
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

    /// A null window is searched as one of the root's later moves would be.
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

    /// `kind` must be [`Expected::Pv`] exactly when the window is open.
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
        // Left over from an earlier search, these would limit extensions wrongly, hide a move from
        // this search, or make the history look back at another game's moves.
        self.root_depth = depth;
        self.extensions.fill(0);
        self.reach.fill(u32::MAX);
        self.excluded.fill(Move::NULL);
        self.heuristics.frames.fill(None);
        self.choose_tunables(board);
        self.negamax(board, depth, ply, alpha, beta, kind)
    }

    /// The score may lie outside the window. Once the search has been stopped it means nothing, and
    /// the caller must throw it away.
    #[inline(always)]
    pub(super) fn negamax(
        &mut self,
        board: &mut Position,
        depth: u32,
        ply: usize,
        alpha: Score,
        beta: Score,
        kind: Expected,
    ) -> Score {
        self.main_node(board, depth, ply, alpha, beta, kind).score()
    }

    #[allow(
        clippy::too_many_lines,
        reason = "the move loop needs about a dozen values worked out above it, and grouping them in a shared type to split the function measured slower"
    )]
    fn main_node(
        &mut self,
        board: &mut Position,
        depth: u32,
        ply: usize,
        mut alpha: Score,
        mut beta: Score,
        kind: Expected,
    ) -> NodeValue {
        // Must come first, so that calls that return early are checked too.
        self.expect(ply, depth, kind, alpha, beta);
        // Must come before `visit`: the quiescence search counts this node itself, so counting it
        // here too would count it twice.
        if depth == 0 {
            debug_assert!(
                self.excluded.get(ply).is_none_or(|m| m.is_null()),
                "ply {ply}: a move left out of a quiescence search"
            );
            let score = self.quiesce(board, ply, alpha, beta);
            return Exit::even_with_a_move_left_out(score).before_the_tablebases();
        }
        self.visit(ply);
        self.table.clear(ply);
        // Checked at every node, so that `go nodes N` stops at N and not a whole subtree later.
        if self.out_of_time() {
            return NodeValue::STOPPED;
        }

        if board.is_repetition() || board.is_insufficient_material() {
            return Exit::even_with_a_move_left_out(DRAW).before_the_tablebases();
        }

        // Extensions can take a line to `MAX_PLY`, where the arrays kept for each ply end, so this
        // must come before anything below reads them.
        if ply >= MAX_PLY {
            let score = self.last_ply(board, ply);
            return Exit::even_with_a_move_left_out(score).before_the_tablebases();
        }
        // Must come before the first child, which may be the null move's or ProbCut's.
        self.reach[ply] = self.reach_at(ply, depth);

        let key = board.key();
        let found = match self.lookup(board, key, depth, ply, &mut alpha, &mut beta) {
            Lookup::Search(found) => found,
            Lookup::Cutoff(value) => return value,
        };

        // The null move, ProbCut and the correction history read this node's evaluation later, from
        // the place where `corrected_eval` keeps it.
        let in_check = board.in_check();
        let keys = CorrectionKeys::of(board);
        // Read before any move is made: the correction and history rows below belong to the side
        // about to move.
        let us = board.side_to_move();
        let raw_eval = self.corrected_eval(board, ply, in_check, &keys, us, found.eval);
        // Only the margins may use the table's score. The evaluation kept for this ply must stay
        // the static one, because the correction history learns from how far the search's score is
        // from it.
        let margins = found.stored.filter(|_| S::TABLE_MARGINS);
        let eval = margin_eval(self.heuristics.evals[ply], margins);

        // Must come before the null move, because after it this rule could only act where the null
        // move had just failed, which is where it is most likely to be wrong. With a move left out
        // the node must be searched, because no margin can say whether another move is as good.
        if let Some(complete) = self.no_move_left_out(ply)
            && let Some(bound) = self.reverse_futility(board, depth, eval, alpha, beta)
        {
            let exit = unless_stalemate(board, complete.exit(bound));
            return found.limits.hold(exit);
        }

        let refused = pass_refused(found.stored, beta);
        if let Some(exit) = self.null_move(board, depth, ply, alpha, beta, refused) {
            return found.limits.hold(unless_stalemate(board, exit));
        }

        // Must come after the exits above: they are cheaper, and this one searches real moves.
        if let Some(exit) = self.probcut(board, depth, ply, alpha, beta, kind) {
            return found.limits.hold(exit);
        }

        // Must be read before the loop raises `alpha`.
        let pv = beta > score::above(alpha);
        // Must come after the exits above and before the loop, so that every rule in the loop and
        // every child uses the shortened depth.
        let depth = self.iir_depth(depth, ply, pv, in_check, found.tt_move);
        // The node is stored at the shortened depth, so its lines must keep to that depth's limit.
        self.reach[ply] = self.reach[ply].min(depth.saturating_add(self.extensions[ply]));

        // If the table's move is legal, there is neither mate nor stalemate, so generating the
        // other moves can wait until it has been searched.
        let stored = if S::STORED_FIRST && is_legal(board, found.tt_move) {
            found.tt_move
        } else {
            Move::NULL
        };
        self.stats.stored_first.add_if(!stored.is_null());
        // Out of check the quiet moves are made only when the picker reaches them, because at many
        // nodes a noisy move cuts first.
        let mut quiets_due = S::STORED_FIRST && !in_check;
        let mut legal = MoveList::new();
        if stored.is_null() {
            legal = if quiets_due {
                generate_noisy(board)
            } else {
                generate_legal(board)
            };
            if quiets_due && legal.is_empty() {
                append_quiet(board, &mut legal);
                quiets_due = false;
            }
            if legal.is_empty() {
                let score = if in_check { mated_in(ply) } else { DRAW };
                let exit = Exit::even_with_a_move_left_out(score);
                return found.limits.hold(exit);
            }
        }
        // Must come after the mate check: checkmate on the hundredth half-move is still checkmate.
        if board.halfmove_clock() >= 100 {
            let exit = Exit::even_with_a_move_left_out(DRAW);
            return found.limits.hold(exit);
        }
        // `singular_verdict` must come before the stored move is searched, because it decides
        // whether that move is extended. It must also come before the moves are sorted, because its
        // verification sorts into the same slots.
        let listed = !stored.is_null() || legal.contains(found.tt_move);
        let hit = found.hit.filter(|_| listed);
        let window = (beta, found.limits.highest());
        let verdict = match self.singular_verdict(board, hit, depth, ply, kind, window) {
            Ok(verdict) => verdict,
            Err(exit) => return found.limits.hold(exit),
        };

        let clock_open = board.halfmove_clock() < 99;
        // Must come after `iir_depth`, because the margin depends on the shortened depth. Like the
        // other margins, it is refused with an open window.
        let futile = !pv && futile_node(&self.tunables, eval, depth, alpha);
        self.stats.futility_nodes.add_if(clock_open && futile);

        let original_alpha = alpha;
        // Must come after `original_alpha` is read, because that decides the stored bound.
        (alpha, _) = narrowed(alpha, beta, found.limits.lowest(), INFINITE);
        let mut best = -INFINITE;
        let mut best_move = Move::NULL;
        // Marked in one place, just before the move is made, so that every rule that skips a move
        // leaves it unmarked without having to say so.
        let mut searched = Searched::default();
        let cut = !stored.is_null() && {
            searched.set(0);
            self.make(board, ply, stored);
            let ext = self.extend(board, board.in_check(), verdict, ply);
            let child = child_depth(depth, ext);
            let score = self.own_window(board, child, ply, alpha, beta, kind, Via::First);
            board.unmake_move(stored);
            let Some(score) = score else {
                return NodeValue::STOPPED;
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
            // It was the only move tried, so it is the only one to learn from.
            self.remember_history(board, ply, &[stored], 0, &searched, depth);
        } else {
            if !stored.is_null() {
                legal = if quiets_due {
                    generate_noisy(board)
                } else {
                    generate_legal(board)
                };
            }
            // The table's move is ordered first, and the others are ranked by the histories as they
            // stand after its search.
            let first = if S::STORED_FIRST {
                stored
            } else {
                found.tt_move
            };
            let (killers, mut picker, contexts) =
                self.order(board, &mut legal, first, ply, quiets_due);

            // The number of moves is not known until the quiet ones are made. Assuming the most is
            // safe, because the rule skips a quiet move only once enough others have come first.
            let count = if quiets_due { usize::MAX } else { legal.len() };
            let late_from = lmp_index(&self.tunables, in_check, pv, depth, count, alpha);
            self.stats
                .lmp_nodes
                .add_if(clock_open && late_from.is_some());
            let gate = SkipGate {
                clock_open,
                futile,
                late_from,
                loss_allowed: loss_allowed(in_check, pv, depth, alpha),
                killers,
            };
            let mut skipped = false;

            while let Some((m, i, quiet_index)) = picker.next_with(
                board,
                &mut legal,
                &mut self.slots[ply],
                || self.heuristics.quiet_tables(us, contexts),
                |list| {
                    let start = list.len();
                    append_quiet(board, list);
                    // A quiet stored move is at the head of the list already.
                    if !stored.is_null() && !stored.is_noisy() {
                        list.remove_from(start, stored);
                    }
                },
            ) {
                // Already searched, above the loop.
                if i == 0 && !stored.is_null() {
                    continue;
                }
                // Not one of the rules that skip a move: the move left out for a singular search is
                // passed over even when every move so far loses.
                if m == self.excluded[ply] {
                    continue;
                }
                // Asked before the move is made, because not making it is what these rules save.
                if self.skips(board, &gate, best, m, i, quiet_index, picker.lost()) {
                    skipped = true;
                    continue;
                }
                searched.set(i);
                let losing = losing_capture(m, i, picker.lost());
                self.make(board, ply, m);
                // Costs nothing once the move is made, and moves that give check are not reduced.
                let gives_check = board.in_check();
                let asked = if m == found.tt_move { verdict } else { 0 };
                let ext = self.extend(board, gives_check, asked, ply);
                let child = child_depth(depth, ext);
                // The first move gets the node's whole window. Each later one is first asked only
                // whether it beats alpha, which is cheaper to answer.
                let mut score = if i == 0 {
                    self.own_window(board, child, ply, alpha, beta, kind, Via::First)
                } else {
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
                // A later move that beats alpha is searched again for its true score. At or above
                // beta there is no need: that already ends the node.
                if i > 0 && score.is_some_and(|s| s > alpha && s < beta) {
                    score = self.own_window(board, child, ply, alpha, beta, kind, Via::Open);
                }
                board.unmake_move(m);
                let Some(score) = score else {
                    return NodeValue::STOPPED;
                };
                if score > best {
                    best = score;
                    best_move = m;
                    if score > alpha {
                        alpha = score;
                        // With a null window, beating alpha ends the node, and its parent never
                        // reads the line.
                        if beta > score::above(original_alpha) {
                            self.table.update(ply, m);
                        }
                        if alpha >= beta {
                            remember_killer(&mut self.heuristics.killers[ply], m);
                            // A skipped move was never searched, so it must not be marked down as
                            // one that failed.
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
            debug_assert!(
                !skipped || best > -TB_WIN_IN_MAX_PLY,
                "a forced loss from a node that skipped a move"
            );
        }
        // A score outside the tablebases' limits is replaced by the nearer limit before it is
        // stored. `TABLE_DEPTH` lets it be used only while the fifty-move count is zero, because at
        // any other count the tablebases' win or loss may be a draw.
        let exit = Exit::even_with_a_move_left_out(best);
        let value = found.limits.hold(exit);
        // The score may lie outside the window, so the bound is worked out from the score. A
        // stopped search never gets here, so nothing half-finished is stored.
        let (bound, depth_stored) = match value.score().cmp(&best) {
            Ordering::Greater => (Bound::Lower, lookup::TABLE_DEPTH),
            Ordering::Less => (Bound::Upper, lookup::TABLE_DEPTH),
            Ordering::Equal => (
                bound_for(best, original_alpha, beta),
                stored_depth(board, depth),
            ),
        };
        let best = value.score();
        self.store(key, ply, depth_stored, best, best_move, bound, raw_eval);
        self.remember_correction(&keys, us, ply, best, best_move, bound, depth);
        value
    }

    fn order(
        &mut self,
        board: &Board,
        legal: &mut MoveList,
        tt_move: Move,
        ply: usize,
        quiets_due: bool,
    ) -> ([Move; 2], Picker, [Frame; OFFSETS.len()]) {
        // The list has no quiet moves yet, so a quiet table move is not there to be moved up and
        // has to be added.
        let ordered = if quiets_due && !tt_move.is_null() && !tt_move.is_noisy() {
            legal.push_front(tt_move);
            1
        } else {
            usize::from(order_first(legal, tt_move))
        };
        let killers = self.heuristics.killers[ply];
        // Read once here: these belong to earlier plies, so no child changes them.
        let contexts = OFFSETS
            .map(|offset| continuation_history::context(&self.heuristics.frames, ply, offset));
        for context in contexts {
            self.stats.continuation_absent.add_if(context.is_none());
        }
        let picker = Picker::new(board, legal, ordered, killers, &mut self.slots[ply])
            .quiets_due(quiets_due);
        (killers, picker, contexts)
    }

    #[inline]
    pub(super) fn visit(&mut self, ply: usize) {
        self.run.nodes += 1;
        self.run.seldepth = self.run.seldepth.max(ply);
        if self.run.nodes & (NODE_PUBLISH_INTERVAL - 1) == 0 {
            self.publish_nodes();
        }
    }

    /// Make every move through this before calling `negamax`, or the child's histories would look
    /// back at the wrong moves.
    pub(super) fn make(&mut self, board: &mut Position, ply: usize, m: Move) {
        self.heuristics.frames[ply] = continuation_history::frame(board, m);
        #[cfg(debug_assertions)]
        {
            self.moved[ply] = m;
        }
        let tt = self.tt;
        board.make_move_then(m, |key| tt.touch(key));
    }

    /// Must be called between making the move and searching its child, because it reads the
    /// position after the move and writes the child's count of extensions. A singular move is
    /// extended even if it is a check from far ahead, and one that would be extended as a check too
    /// still gets only one ply.
    pub(super) fn extend(&mut self, board: &Board, check: bool, verdict: i32, ply: usize) -> i32 {
        let taken = self.extensions[ply];
        let checked = extension(board, check, ply + 1, self.root_depth);
        let singular = verdict > 0 && within_reach(ply + 1, self.root_depth);
        // A check may decide the line, so a doubt about the move does not make its search
        // shallower.
        let asked = if check || verdict > 0 {
            checked.max(u32::from(singular)).cast_signed()
        } else {
            verdict
        };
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

    /// The limit is a count from the root, so `depth` is added to what the line has already taken.
    /// A node may never allow more than the one above it does.
    pub(super) fn reach_at(&self, ply: usize, depth: u32) -> u32 {
        let own = depth.saturating_add(self.extensions[ply]);
        ply.checked_sub(1)
            .map_or(own, |above| own.min(self.reach[above]))
    }

    /// A node with a move left out has no table move on purpose, and is already searched at about
    /// half depth, so it is not shortened again.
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

    /// Debug builds check that the kind of node agrees with its window, and record the call if a
    /// test asked for that.
    pub(super) fn expect(
        &mut self,
        ply: usize,
        depth: u32,
        kind: Expected,
        alpha: Score,
        beta: Score,
    ) {
        debug_assert!(alpha < beta, "ply {ply} depth {depth}: {alpha} to {beta}");
        debug_assert_eq!(
            kind == Expected::Pv,
            beta > score::above(alpha),
            "ply {ply} depth {depth}: {kind:?}"
        );
        #[cfg(debug_assertions)]
        {
            let asked = self.asked.take();
            // Not indexed directly, because a test calls this past the last ply.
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

    /// The same as [`Expected::child`], except that debug builds record how the kind was worked
    /// out.
    pub(super) fn derive(&mut self, parent: Expected, via: Via) -> Expected {
        #[cfg(debug_assertions)]
        {
            self.asked = Some((parent, via));
        }
        parent.child(via)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "passing these as separate values measured 0.21% faster than grouping them in a shared type"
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

    /// Read every child's score through this. It turns the score round to this side's view, and
    /// gives nothing once the search has been stopped, so that a meaningless score cannot be used.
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

/// One bit for each move in the node's list, by its index.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Searched([u64; MAX_MOVES / 64]);

impl Searched {
    /// An index past the end panics here. Losing the bit silently would mark the wrong move.
    pub(super) fn set(&mut self, index: usize) {
        self.0[index / 64] |= 1 << (index % 64);
    }

    pub(super) fn contains(&self, index: usize) -> bool {
        self.0[index / 64] & (1 << (index % 64)) != 0
    }
}

impl Heuristics {
    /// Call this only when the picker reaches the quiet moves, so that they are ranked by the
    /// histories as they stand then.
    fn quiet_tables(&self, us: Colour, contexts: [Frame; OFFSETS.len()]) -> Tables<'_> {
        Tables {
            butterfly: self.history.side(us),
            continuation: contexts.map(|context| context.map(|c| self.conthist.row(c))),
        }
    }
}

/// Reverse futility and the null move can end a node before its moves are generated, so they could
/// miss a stalemate. That matters only when they claim more than a draw, so the check is made only
/// then.
#[inline]
fn unless_stalemate(board: &Board, exit: Exit) -> Exit {
    if exit.score() <= DRAW || has_legal_move(board) {
        exit
    } else {
        Exit::even_with_a_move_left_out(DRAW)
    }
}

#[cfg(test)]
mod tests;
