// SPDX-License-Identifier: GPL-3.0-or-later

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cadence_core::position::Board;
use cadence_core::{Colour, Move, MoveList, generate_legal, parse_uci, to_uci};

use super::answer::{self, Answer, DEADLINE_GRACE, Finishing, STOP_WAIT};
use super::say::say;
use super::threads::{ParallelGo, parallel_search, single_search};
use super::{Played, Running, Session, Thinking};
use crate::position::Position;
use crate::search::{KEYWORDS, Learned, Limits, PonderHit, search_thread};
use crate::syzygy::{Rank, Tables};
use crate::time;
use crate::transposition_table::Table;

impl Session {
    /// After a `position` that failed, nothing is searched and the answer is `bestmove 0000`. A
    /// search still running must be stopped first, so that its own answer is given before that one.
    pub(super) fn go_unless_refused<'a>(&mut self, tokens: impl Iterator<Item = &'a str>) {
        let Some(why) = self.refused.clone() else {
            self.go(tokens);
            return;
        };
        self.stop_search();
        say(format_args!(
            "info string go: the last position command failed ({why}); searching nothing"
        ));
        say(format_args!("bestmove 0000"));
    }

    pub(super) fn go<'a>(&mut self, tokens: impl Iterator<Item = &'a str>) {
        // The clock has been running since the GUI sent the line, so the time must be read before
        // the old search is stopped.
        let received = Instant::now();
        self.stop_search();
        let tokens: Vec<&str> = tokens.collect();
        let (limits, thinking) = self.limits_for(&tokens, received);
        let stop = Arc::new(AtomicBool::new(false));
        let ponder_hit = Arc::new(PonderHit::new());
        let mut board = self.board.duplicate();
        let Some(root_filter) = search_moves(&tokens, &generate_legal(&board)) else {
            say(format_args!(
                "info string go: searchmoves names no legal move here; searching nothing"
            ));
            say(format_args!("bestmove 0000"));
            return;
        };
        // An answer is owed whatever happens next, so one is ready before anything can fail to
        // start.
        let fallback = first_answer(&board, &root_filter, self.chess960);
        let answer = Arc::new(Answer::new(
            generate_legal(&board),
            self.chess960,
            fallback.clone(),
        ));
        let us = board.side_to_move();
        let hard = time::budget(&limits, us).map(|b| Duration::from_millis(b.hard));
        let hit_hard = time::hit_budget(&limits, us).map(|b| Duration::from_millis(b.hard));
        let (tables, net) = (self.tables.clone(), self.active_net());
        let chess960 = self.chess960;
        let level = self.level();
        let (threads, multipv) = self.threads_and_lines(level.is_some());
        let ponder = self.ponder;
        let tunables = self.tunables;
        // Lent to the thread and returned by it. There is a set for each thread the option names,
        // even where a level searches on one, so that the helpers' sets are kept.
        let mut learned = std::mem::take(&mut self.learned);
        learned.resize_with(self.threads, Learned::new);
        let thread = {
            let stop = Arc::clone(&stop);
            let ponder_hit = Arc::clone(&ponder_hit);
            // The thread holds its own handle, so that it still has this table if `Hash` replaces
            // the session's.
            let tt = Arc::clone(&self.tt);
            let answer = Arc::clone(&answer);
            // A search needs more stack than a spawned thread can be counted on to have by default.
            search_thread().name("search".to_string()).spawn(move || {
                let _finishing = Finishing(&answer);
                let legal = generate_legal(&board);
                let on_hit = hit_hard.map(|hard| (&*ponder_hit, hard));
                let go_on = || probing_allowed(&stop, received, hard, on_hit);
                let (root_filter, decided, rank) =
                    tablebase_root(tables.as_deref(), &mut board, root_filter, &go_on);
                let mut pos = Position::scored_by(board, net);
                // One thread and many take the same input and return here, so that `bestmove` is
                // written in one place.
                let go = ParallelGo {
                    board: &mut pos,
                    limits,
                    received,
                    stop: &stop,
                    ponder_hit: &ponder_hit,
                    tt: &tt,
                    chess960,
                    threads,
                    multipv,
                    level,
                    tunables,
                    root_filter: &root_filter,
                    tables: tables.as_ref(),
                    decided,
                    rank,
                    learned: &mut learned,
                    answer: &answer,
                };
                let (best, pv) = if threads == 1 {
                    single_search(go)
                } else {
                    parallel_search(go)
                };
                let spelled = to_uci(best, &legal, chess960);
                // A ponder move is named only where the GUI has said that it ponders.
                match ponder
                    .then(|| ponder_move(&mut pos, best, &pv, &tt, chess960))
                    .flatten()
                {
                    Some(reply) => answer.give(&format!("bestmove {spelled} ponder {reply}")),
                    None => answer.give(&format!("bestmove {spelled}")),
                }
                (learned, Instant::now())
            })
        };
        match thread {
            Ok(thread) => {
                if let Some(hard) = hard {
                    answer::watch(&answer, &stop, received + hard + DEADLINE_GRACE);
                }
                self.search = Some(Running {
                    stop,
                    ponder_hit,
                    thread,
                    thinking,
                    answer,
                    hit_hard,
                });
            }
            Err(e) => not_started(&e, &fallback),
        }
    }

    /// A level sets its own number of lines, and its move can be repeated only on one thread, so it
    /// takes one of each and says so.
    fn threads_and_lines(&self, level: bool) -> (usize, usize) {
        if !level {
            return (self.threads, self.multipv);
        }
        if self.threads > 1 || self.multipv > 1 {
            say(format_args!(
                "info string go: UCI_LimitStrength is on, so this search runs on one thread \
                 and shows one line"
            ));
        }
        (1, 1)
    }

    /// The running search is told and not started again, so that it keeps what it has found. Its
    /// clock runs from when this line was read.
    pub(super) fn ponderhit(&mut self) {
        let read = Instant::now();
        if let Some(running) = &mut self.search {
            running.ponder_hit.hit_at(read);
            // From here on the move is the engine's to make, and the time is taken from its clock.
            if let Some(thinking) = &mut running.thinking {
                thinking.from = read;
                thinking.pondering = false;
                thinking.hit = true;
            }
            if let Some(hard) = running.hit_hard.take() {
                let deadline = read + hard + DEADLINE_GRACE;
                answer::watch(&running.answer, &running.stop, deadline);
            }
        }
    }

    /// Also returns the clock the move is answered on, where the side to move has one.
    fn limits_for(&mut self, tokens: &[&str], received: Instant) -> (Limits, Option<Thinking>) {
        let mut limits = Limits::parse(tokens.iter().copied());
        limits.move_overhead = Some(self.move_overhead);
        let us = self.board.side_to_move();
        self.read_lag(&limits, us);
        limits.lag = self.lag;
        limits.move_number = Some(u32::from(self.board.fullmove_number()));
        // A missing clock reads as zero, so the search answers after one depth and the engine looks
        // broken. Saying so tells the GUI's user where the fault is.
        if !limits.infinite
            && limits.movetime.is_none()
            && limits.is_clocked()
            && limits.clock(us).is_none()
        {
            say(format_args!(
                "info string go: no clock for the side to move; treating it \
                 as none left rather than as unlimited"
            ));
        }
        let thinking = if limits.infinite || limits.movetime.is_some() {
            None
        } else {
            limits.clock(us).map(|(clock, inc)| Thinking {
                side: us,
                clock,
                inc,
                from: received,
                pondering: limits.ponder,
                hit: false,
            })
        };
        (limits, thinking)
    }

    /// What the moves since the last plain `go` lost is the clock they should have left, less the
    /// clock that this `go` gives, shared among them. A `go ponder` is not read, because a GUI
    /// playing on a server works out that clock itself, before the server has charged the move.
    fn read_lag(&mut self, limits: &Limits, us: Colour) {
        if limits.ponder {
            return;
        }
        let (Some(played), Some((clock, _))) = (self.played.take(), limits.clock(us)) else {
            return;
        };
        if played.side == us {
            let left = played
                .clock
                .saturating_add(played.inc)
                .saturating_sub(played.spent);
            let lost = left.saturating_sub(clock) / played.moves.max(1);
            self.lag = Some(time::fold_lag(self.lag, lost));
        }
    }

    /// A move made after a `ponderhit` is added to the moves before it, because the server has not
    /// given a clock since. With no move before it there is nothing to count from, so it is `None`.
    fn with_move(&self, thinking: Thinking, spent: u64) -> Option<Played> {
        if !thinking.hit {
            return Some(Played {
                side: thinking.side,
                clock: thinking.clock,
                inc: thinking.inc,
                spent,
                moves: 1,
            });
        }
        let before = self.played.filter(|p| p.side == thinking.side)?;
        Some(Played {
            inc: before.inc.saturating_add(thinking.inc),
            spent: before.spent.saturating_add(spent),
            moves: before.moves.saturating_add(1),
            ..before
        })
    }

    /// The search thread prints its `bestmove` as it ends and returns the histories it was lent. If
    /// it failed to start, panicked or is held up they are lost, and the next `go` starts with
    /// empty ones.
    pub(super) fn stop_search(&mut self) {
        if let Some(running) = self.search.take() {
            running.stop.store(true, Ordering::Relaxed);
            if !running.answer.wait(STOP_WAIT) {
                running
                    .answer
                    .give_standing("the search did not stop when asked");
                return;
            }
            // A panic in the search thread is not said again here, because the panic hook has
            // reported it.
            if let Ok((learned, printed)) = running.thread.join() {
                self.learned = learned;
                // Where the session answered for a thread that was held up, the clock stopped at
                // that answer.
                let answered = running.answer.given_at().unwrap_or(printed);
                match running.thinking {
                    // A ponder that was never hit did not play a move, so the moves before it still
                    // wait for the clock that measures them.
                    Some(thinking) if thinking.pondering => {}
                    Some(thinking) => {
                        let spent = answered
                            .saturating_duration_since(thinking.from)
                            .as_millis();
                        let spent = u64::try_from(spent).unwrap_or(u64::MAX);
                        self.played = self.with_move(thinking, spent);
                    }
                    None => self.played = None,
                }
            }
        }
    }

    /// A new game, another evaluation and `Clear Hash` all empty the table and the histories
    /// together, and do it here. The search must be stopped first, because it holds the histories.
    pub(super) fn forget(&mut self) {
        self.stop_search();
        self.tt.clear_with(self.threads);
        self.clear_learned();
    }

    /// Must come after `stop_search`, which gets the histories back from the search.
    pub(super) fn clear_learned(&mut self) {
        for learned in &mut self.learned {
            learned.clear();
        }
    }
}

/// The move to answer with if the search never gives one, spelled as `bestmove` spells it.
fn first_answer(board: &Board, filter: &[Move], chess960: bool) -> String {
    let legal = generate_legal(board);
    match filter.first().or(legal.as_slice().first()) {
        Some(&m) => to_uci(m, &legal, chess960),
        None => "0000".to_string(),
    }
}

/// A GUI waits for a `bestmove` after every `go`, so a search that cannot start must still answer.
fn not_started(e: &std::io::Error, fallback: &str) {
    say(format_args!(
        "info string go: could not start the search thread: {e}"
    ));
    say(format_args!("bestmove {fallback}"));
}

/// Asked before each probe at the root, so that a stop or a spent clock waits for one probe at
/// most. A read that the operating system has blocked must finish before this is asked again.
fn probing_allowed(
    stop: &AtomicBool,
    received: Instant,
    hard: Option<Duration>,
    on_hit: Option<(&PonderHit, Duration)>,
) -> bool {
    if stop.load(Ordering::Relaxed) {
        return false;
    }
    // A ponder probes on until it is hit, and then for as long as a search started at the hit
    // would.
    if let Some((hit, hard)) = on_hit {
        return hit.received().is_none_or(|at| at.elapsed() < hard);
    }
    hard.is_none_or(|hard| received.elapsed() < hard)
}

/// Narrows `filter`, which is empty where every move is allowed, to the moves the tables rank best,
/// and says whether they were ranked by distance and what the tables read. Nothing is changed where
/// no table covers the root or where `go_on` stops the ranking.
fn tablebase_root(
    tables: Option<&Tables>,
    board: &mut Board,
    filter: Vec<Move>,
    go_on: &dyn Fn() -> bool,
) -> (Vec<Move>, bool, Option<Rank>) {
    let Some(tables) = tables else {
        return (filter, false, None);
    };
    tables.reset_hits();
    match tables.rank_root_while(board, &filter, go_on) {
        Some(ranked) => (ranked.moves, ranked.decided, Some(ranked.verdict)),
        None => (filter, false, None),
    }
}

/// Empty where the word `searchmoves` is absent, which allows every move. `None` where it names no
/// legal move, and then nothing is searched.
fn search_moves(tokens: &[&str], legal: &MoveList) -> Option<Vec<Move>> {
    let Some(at) = tokens.iter().position(|&t| t == "searchmoves") else {
        return Some(Vec::new());
    };
    let mut moves = Vec::new();
    let named = tokens[at + 1..]
        .iter()
        .take_while(|t| !KEYWORDS.contains(t));
    for &token in named {
        match parse_uci(legal, token) {
            Some(m) => moves.push(m),
            None => say(format_args!(
                "info string go: searchmoves {token} is not a legal move here; left out"
            )),
        }
    }
    (!moves.is_empty()).then_some(moves)
}

/// The reply is checked and spelled on the board after `best`, where it would be played. If the
/// line ended at `best` because the table cut it there, the reply is the move the table holds.
fn ponder_move(
    board: &mut Position,
    best: Move,
    pv: &[Move],
    tt: &Table,
    chess960: bool,
) -> Option<String> {
    if pv.first() != Some(&best) {
        return None;
    }
    board.make_move(best);
    let legal = generate_legal(board);
    let reply = pv
        .get(1)
        .copied()
        .or_else(|| tt.probe(board.key()).map(|hit| hit.mv));
    let spelled = reply
        .filter(|&m| legal.contains(m))
        .map(|m| to_uci(m, &legal, chess960));
    board.unmake_move(best);
    spelled
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use cadence_core::position::Board;
    use cadence_core::{generate_legal, parse_uci};

    use super::{ponder_move, probing_allowed};
    use crate::position::Position;
    use crate::search::{Limits, PonderHit, Search};
    use crate::transposition_table::{Bound, Table};

    /// White takes a queen. The test stores a deep exact entry for the position after it, so that
    /// the search's line ends at the capture.
    const QUEEN_TAKEN: &str = "4k3/8/8/3q4/4P3/8/8/4K3 w - - 0 1";

    #[test]
    fn a_line_cut_after_the_root_s_move_takes_its_reply_from_the_table() {
        let stop = AtomicBool::new(false);
        let tt = Table::new(1).expect("a one mebibyte table");
        let root = Board::from_fen(QUEEN_TAKEN).expect("a fen");
        let take = parse_uci(&generate_legal(&root), "e4d5").expect("a legal move");
        let mut after = Board::from_fen(QUEEN_TAKEN).expect("a fen");
        after.play(take);
        let reply = parse_uci(&generate_legal(&after), "e8d7").expect("a legal reply");
        tt.store(after.key(), reply, -900, 40, Bound::Exact);

        let mut board = Position::new(root);
        let mut search = Search::new(&stop, &tt);
        search.set_limits(Limits::depth(4));
        let best = search.run(&mut board, &mut std::io::sink());
        let pv = search.pv().to_vec();
        assert_eq!(best, take, "the capture was not chosen");
        assert_eq!(pv, vec![take], "the line did not stop at the capture");
        assert_eq!(
            ponder_move(&mut board, best, &pv, &tt, false).as_deref(),
            Some("e8d7"),
            "the table's reply"
        );

        let empty = Table::new(1).expect("a one mebibyte table");
        assert_eq!(
            ponder_move(&mut board, best, &pv, &empty, false),
            None,
            "no entry"
        );
        let elsewhere = Board::from_fen("4k3/8/8/8/8/8/8/R3K3 w - - 0 1").expect("a fen");
        let illegal = parse_uci(&generate_legal(&elsewhere), "a1a8").expect("a legal move there");
        let wrong = Table::new(1).expect("a one mebibyte table");
        wrong.store(after.key(), illegal, 0, 40, Bound::Exact);
        assert_eq!(
            ponder_move(&mut board, best, &pv, &wrong, false),
            None,
            "an illegal move"
        );

        let line = [take, reply];
        assert_eq!(
            ponder_move(&mut board, best, &line, &empty, false).as_deref(),
            Some("e8d7"),
            "the line's own reply comes first"
        );
    }

    #[test]
    fn root_probing_stops_at_the_deadline_a_hit_brings() {
        let stop = AtomicBool::new(false);
        let received = Instant::now();
        let late = PonderHit::new();
        let on_late = Some((&late, Duration::from_millis(50)));
        assert!(
            probing_allowed(&stop, received, None, on_late),
            "a ponder not yet hit probes on"
        );
        let past = Instant::now()
            .checked_sub(Duration::from_millis(100))
            .expect("an instant 100 ms back");
        late.hit_at(past);
        assert!(
            !probing_allowed(&stop, received, None, on_late),
            "a hit 100 ms back, with 50 ms to spend, probed on"
        );
        let early = PonderHit::new();
        early.hit();
        let on_early = Some((&early, Duration::from_secs(60)));
        assert!(
            probing_allowed(&stop, received, None, on_early),
            "inside the hit's deadline"
        );
        stop.store(true, Ordering::Relaxed);
        assert!(
            !probing_allowed(&stop, received, None, on_early),
            "stop still ends it"
        );
    }
}
