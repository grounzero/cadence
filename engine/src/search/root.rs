// SPDX-License-Identifier: GPL-3.0-or-later

//! The search from the root: one deeper iteration after another, each around the score of the last.
//! The rest of the search never calls back into this.

use std::io::Write;

use cadence_core::{Move, MoveList, generate_legal};

use super::depth::child_depth;
use super::sealed::{Evidence, Keeps};
use super::{Expected, MAX_DEPTH, Search, Via};
use crate::level;
use crate::position::Position;
use crate::score::{self, DRAW, INFINITE, Score, mated_in};
use crate::time;
use crate::tune::{MILLI, Tunable};

/// Recorded for the tests, so that they need not rely on the line in the table, which is what they
/// check.
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub(super) enum RootStep {
    Window {
        depth: u32,
        alpha: Score,
        beta: Score,
    },
    /// `faced` is alpha when the move's search began.
    Searched {
        mv: Move,
        faced: Score,
        score: Score,
    },
    /// The search was stopped during this move. `won_null` if it had already beaten alpha in a null
    /// window.
    Cut {
        mv: Move,
        faced: Score,
        won_null: bool,
    },
}

/// Capped at the deepest the search can go, so that a huge number from the GUI cannot overflow.
fn mate_plies(n: u32) -> i32 {
    let plies = n.saturating_mul(2).saturating_sub(1).min(MAX_DEPTH);
    i32::try_from(plies).unwrap_or(i32::MAX)
}

impl<S: crate::search::Settings> Search<'_, S> {
    /// Returns `Move::NULL` if there is no legal move. After `go infinite` or `go ponder` it waits
    /// for the GUI before returning.
    pub fn run(&mut self, board: &mut Position, out: &mut dyn Write) -> Move {
        // Once for each `go`, however many threads there are, so it cannot be in `begin`, which
        // every thread runs.
        self.tt.new_search();
        self.run_in_current_generation(board, out)
    }

    /// For threads that search together: whoever starts them must have called `new_search` once for
    /// all of them.
    pub(crate) fn run_in_current_generation(
        &mut self,
        board: &mut Position,
        out: &mut dyn Write,
    ) -> Move {
        self.begin(board);

        let legal = generate_legal(board);
        if legal.is_empty() {
            self.run.score = if board.in_check() { mated_in(0) } else { DRAW };
            // A GUI takes the score from the last `info` line, so there must be one. Written by
            // hand, because the usual formatter would print `mate -0`.
            let said = if board.in_check() { "mate 0" } else { "cp 0" };
            let _ = writeln!(out, "info depth 0 score {said}");
            let _ = out.flush();
            self.wait_if_open_ended();
            self.publish_nodes();
            return Move::NULL;
        }
        let mut root_moves: Vec<Move> = legal.iter().collect();
        if root_moves.iter().any(|m| self.root_filter.contains(m)) {
            root_moves.retain(|m| self.root_filter.contains(m));
        }
        // The list is not empty here, so this cannot divide by zero.
        let root_count = root_moves.len();
        root_moves.rotate_left(self.worker_index % root_count);
        self.run.root_count = root_count;

        let max_depth = self.limits.depth.unwrap_or(u32::MAX).clamp(1, MAX_DEPTH);
        let mut previous: Option<Score> = None;
        for depth in 1..=max_depth {
            self.root_depth = depth;
            // Reset here, because it is printed beside this iteration's depth.
            self.run.seldepth = 0;
            // With several lines to report, each leaves out the moves that the earlier ones took.
            let wanted = self.multipv.min(root_moves.len());
            self.run.lines.clear();
            let mut partial = (root_moves[0], -INFINITE);
            for _ in 0..wanted {
                let (best, score) =
                    self.aspirate(board, (&legal, &root_moves), depth, out, previous);
                if self.run.aborted {
                    partial = (best, score);
                    break;
                }
                self.keep_line(best, score);
            }
            if self.run.aborted {
                // If not even the first iteration finished, play the best move searched so far, or
                // simply the first, so that there is always a move.
                if self.run.completed_depth == 0 {
                    self.run.pv.clear();
                    // Prefer a line that was finished: it was searched in full and knows the
                    // expected reply.
                    if let Some(line) = self.run.lines.first() {
                        self.run.best = line.mv;
                        self.run.score = line.score;
                        self.run.pv.extend_from_slice(&line.pv);
                    } else {
                        let (best, score) = partial;
                        self.run.best = best;
                        self.run.score = if score == -INFINITE { DRAW } else { score };
                        self.run.pv.push(best);
                    }
                } else if S::KEEPS_LATER {
                    self.play_later();
                }
                break;
            }
            self.run.completed_depth = depth;
            // The sort must be stable, so that lines with equal scores keep the order of the root
            // moves.
            self.run
                .lines
                .sort_by_key(|line| std::cmp::Reverse(line.score));
            let (best, score) = (self.run.lines[0].mv, self.run.lines[0].score);
            previous = Some(score);
            self.run.best = best;
            self.run.score = score;
            self.publish_standing(best);
            // Only completed iterations are recorded, because how long the same move has stayed
            // best decides how much time to use.
            self.run.roots.push((best, score));
            self.run.pv.clear();
            self.run.pv.extend_from_slice(&self.run.lines[0].pv);
            for number in 1..=self.run.lines.len().min(self.shown) {
                self.report(board, number, out);
            }
            // Search the best move first next time. A good first move raises alpha early, and the
            // other moves are then refused with less work.
            if let Some(i) = root_moves.iter().position(|&m| m == best) {
                root_moves[..=i].rotate_right(1);
            }
            // Swapped to save a copy; `lines` is cleared when the next iteration starts.
            std::mem::swap(&mut self.run.lines, &mut self.run.accepted);
            // `go mate` asks for a mate in at most `n` moves, and this is one.
            if let Some(n) = self.limits.mate
                && score >= score::lowered_by(score::MATE, mate_plies(n))
            {
                break;
            }
            // Times are kept while pondering too, because a `ponderhit` judges every iteration so
            // far.
            if self.clock.budget.or(self.clock.budget_on_hit).is_some() {
                let elapsed = self.elapsed_ms();
                self.run.iterations.push(elapsed);
            }
            // Must come before the time check below, so that the check uses the time limit the
            // `ponderhit` brought.
            if self.absorb_ponder_hit() && !self.would_have_started() {
                break;
            }
            // Stop if this move has had its share of time, which shrinks while it stays best and
            // grows when its score falls. Stop too if the next iteration would probably not finish.
            if let Some(b) = self.clock.budget
                && !time::starts_another(
                    &self.limits,
                    b,
                    &self.run.iterations,
                    self.stable_iterations(),
                    self.drop_scale(),
                    self.clock.hit_at,
                )
            {
                break;
            }
        }
        self.wait_if_open_ended();
        self.publish_nodes();
        self.run.best
    }

    /// Three kinds of move may already have beaten the completed iteration's: the last to beat
    /// alpha, one stopped while being searched again, and one that beat an earlier window. Plays
    /// the one with the highest score so far, but the reported score stays the completed
    /// iteration's, the only one that covers every move.
    fn play_later(&mut self) {
        // With more than one line, the table may hold any of them.
        if self.multipv != 1 {
            return;
        }
        let completed = self.run.best;
        let (cut, failed_high) = match self.kept.evidence() {
            Some(evidence) => (evidence.cut.take(), evidence.failed_high.take()),
            None => (None, None),
        };
        let alpha = cut.map_or(-INFINITE, |(alpha, _)| alpha);
        // Highest score first. On a tie, the most recent evidence wins.
        let mut candidates: Vec<(Score, u8, Move, Vec<Move>)> = Vec::new();
        if let Some((_, Some(winner))) = cut {
            candidates.push((score::raised_by(alpha, 1), 0, winner, vec![winner]));
        }
        if let Some(&first) = self.table.line(0).first() {
            candidates.push((alpha, 1, first, self.table.line(0).to_vec()));
        }
        if let Some((mv, bound, line)) = failed_high {
            candidates.push((bound, 2, mv, line));
        }
        candidates.sort_by_key(|&(bound, rank, ..)| (std::cmp::Reverse(bound), rank));
        // Data generation decides whether to keep a position from both the move and the score, so a
        // capture must not stand beside a quiet move's score, or the other way round.
        let Some((_, _, mv, line)) = candidates
            .into_iter()
            .find(|&(_, _, mv, _)| mv == completed || mv.is_noisy() == completed.is_noisy())
        else {
            return;
        };
        if mv != completed {
            self.run.best = mv;
            self.run.pv.clear();
            self.run.pv.extend_from_slice(&line);
        }
    }

    /// Call after `run`: choosing a weaker move costs the search nothing. The moves it chose from
    /// are printed too.
    pub fn sample(
        &mut self,
        policy: level::Policy,
        board: &mut Position,
        out: &mut dyn Write,
    ) -> Move {
        if self.run.accepted.len() >= 2 {
            self.choose(policy, board);
        }
        self.report_level(board, out);
        self.run.best
    }

    fn choose(&mut self, policy: level::Policy, board: &Position) {
        let best = self.run.accepted[0].score;
        // The lines are sorted, so everything after the first one outside the margin is outside it
        // too.
        let admitted = self
            .run
            .accepted
            .iter()
            .take_while(|line| score::gap(best, line.score) <= policy.margin)
            .count()
            .max(1);
        let deficits: Vec<i32> = self.run.accepted[..admitted]
            .iter()
            .map(|line| score::gap(best, line.score))
            .collect();
        // Made only from the position and the move number, so that the choice does not depend on
        // how fast the machine is. The move number lets a repeated position get a different move.
        let seed = board.board().key() ^ u64::from(board.board().fullmove_number()).rotate_left(32);
        let chosen = level::choose(&deficits, policy.halving, seed);
        let line = &self.run.accepted[chosen];
        self.run.best = line.mv;
        self.run.score = line.score;
        self.run.pv.clear();
        self.run.pv.extend_from_slice(&line.pv);
    }

    /// Searches with a narrow window around the last score, which is faster when the score holds.
    /// Not used with several lines, because the later ones score lower and would miss the window.
    fn aspirate(
        &mut self,
        board: &mut Position,
        root: (&MoveList, &[Move]),
        depth: u32,
        out: &mut dyn Write,
        previous: Option<Score>,
    ) -> (Move, Score) {
        // What was kept belongs to the iteration before.
        if S::KEEPS_LATER
            && let Some(evidence) = self.kept.evidence()
        {
            *evidence = Evidence::default();
        }
        let shallowest = self.tunables.unsigned(Tunable::AspirationDepth);
        let centre = previous
            .filter(|&p| self.multipv == 1 && depth >= shallowest && !score::is_decisive(p));
        let Some(centre) = centre else {
            return self.search_root(board, root, depth, out, -INFINITE, INFINITE);
        };
        let mut delta = self.tunables.get(Tunable::AspirationDelta);
        let widening = i64::from(self.tunables.get(Tunable::AspirationWidening));
        // The centre is never a mate or tablebase score, so a margin can always be added.
        let mut alpha = score::margin_below(centre, delta).map_or(-INFINITE, |a| a.max(-INFINITE));
        let mut beta = score::margin_above(centre, delta).map_or(INFINITE, |b| b.min(INFINITE));
        loop {
            let (best, score) = self.search_root(board, root, depth, out, alpha, beta);
            if self.run.aborted {
                return (best, score);
            }
            // Widen the side that failed, and open it fully once it passes any ordinary score. The
            // window must grow each time, or this could loop for ever.
            let scaled = i64::from(delta) * widening / i64::from(MILLI);
            let wider = i32::try_from(scaled)
                .unwrap_or(i32::MAX)
                .max(delta.saturating_add(1));
            if score <= alpha && alpha > -INFINITE {
                if S::KEEPS_LATER
                    && let Some(evidence) = self.kept.evidence()
                {
                    evidence.failed_high = None;
                }
                // Bring beta halfway down as well. That makes the next search quicker without
                // trusting that the score will stay low.
                beta = score::midway(alpha, beta);
                alpha = match score::margin_below(score, wider) {
                    Some(far) if far > -score::MAX_EVAL => far,
                    _ => -INFINITE,
                };
            } else if score >= beta && beta < INFINITE {
                if S::KEEPS_LATER
                    && let Some(evidence) = self.kept.evidence()
                {
                    evidence.failed_high = Some((best, score, self.table.line(0).to_vec()));
                }
                beta = match score::margin_above(score, wider) {
                    Some(far) if far < score::MAX_EVAL => far,
                    _ => INFINITE,
                };
            } else {
                return (best, score);
            }
            delta = wider;
        }
    }

    /// `root` holds every legal move, needed to name a move for `currmove`, and the moves to
    /// search, in order.
    fn search_root(
        &mut self,
        board: &mut Position,
        root: (&MoveList, &[Move]),
        depth: u32,
        out: &mut dyn Write,
        mut alpha: Score,
        beta: Score,
    ) -> (Move, Score) {
        let (legal, moves) = root;
        self.expect(0, depth, Expected::Pv, alpha, beta);
        self.visit(0);
        self.table.clear(0);
        // `negamax` sets this for every other node, but the root is not searched through it.
        self.reach[0] = self.reach_at(0, depth);
        #[cfg(test)]
        self.run.trace.push(RootStep::Window { depth, alpha, beta });
        let mut best = Move::NULL;
        let mut best_score = -INFINITE;
        // Not the same as the index: moves taken by earlier lines are left out.
        let mut searched = 0;
        for (i, &m) in moves.iter().enumerate() {
            if self.run.lines.iter().any(|line| line.mv == m) {
                continue;
            }
            if searched == 0 {
                best = m;
            }
            self.name_current(m, i + 1, legal, out);
            self.make(board, 0, m);
            let ext = self.extend(board, board.in_check(), false, 0);
            let child = child_depth(depth, ext);
            let mut score = if searched == 0 {
                let first = self.derive(Expected::Pv, Via::First);
                self.child(board, child, 0, alpha, beta, first)
            } else {
                let later = self.derive(Expected::Pv, Via::Null);
                self.child(board, child, 0, alpha, score::above(alpha), later)
            };
            let inside = searched > 0 && score.is_some_and(|s| s > alpha && s < beta);
            #[cfg(test)]
            let won_null = inside;
            // Only data generation needs this, and the constant keeps it out of the search that
            // plays.
            let null_won = S::KEEPS_LATER && inside;
            if inside {
                let open = self.derive(Expected::Pv, Via::Open);
                score = self.child(board, child, 0, alpha, beta, open);
            }
            board.unmake_move(m);
            searched += 1;
            #[cfg(test)]
            self.run.trace.push(match score {
                None => RootStep::Cut {
                    mv: m,
                    faced: alpha,
                    won_null,
                },
                Some(score) => RootStep::Searched {
                    mv: m,
                    faced: alpha,
                    score,
                },
            });
            let Some(score) = score else {
                if S::KEEPS_LATER
                    && let Some(evidence) = self.kept.evidence()
                {
                    evidence.cut = Some((alpha, null_won.then_some(m)));
                }
                break;
            };
            // This move now has a finished search, which replaces what an earlier window said of
            // it.
            if S::KEEPS_LATER
                && let Some(evidence) = self.kept.evidence()
                && evidence.failed_high.as_ref().is_some_and(|k| k.0 == m)
            {
                evidence.failed_high = None;
            }
            if score > best_score {
                best_score = score;
                best = m;
                if score > alpha {
                    alpha = score;
                    self.table.update(0, m);
                    if alpha >= beta {
                        break;
                    }
                }
            }
        }
        (best, best_score)
    }
}

#[cfg(test)]
mod tests;
