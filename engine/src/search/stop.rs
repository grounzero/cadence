// SPDX-License-Identifier: GPL-3.0-or-later

//! When a search stops: the clock and node limits, a ponder hit and the decision whether another iteration starts.

use std::sync::OnceLock;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use cadence_core::Move;

use super::{CLOCK_INTERVAL, Search};
use crate::score::{DRAW, Score};
use crate::time;

/// A `ponderhit` to a search already running: that it came, and when it was read.
#[derive(Debug, Default)]
pub struct PonderHit {
    at: OnceLock<Instant>,
}

impl PonderHit {
    #[must_use]
    pub fn new() -> PonderHit {
        PonderHit::default()
    }

    /// Read now; a second hit changes nothing.
    pub fn hit(&self) {
        self.hit_at(Instant::now());
    }

    /// Read at `at`, for a caller that took the time when the line arrived.
    pub fn hit_at(&self, at: Instant) {
        let _ = self.at.set(at);
    }

    /// `None` until a hit.
    #[must_use]
    pub fn received(&self) -> Option<Instant> {
        self.at.get().copied()
    }
}

impl<S: crate::search::Settings> Search<'_, S> {
    /// The limits and stop flag at every node; the clock only every `CLOCK_INTERVAL` nodes, and
    /// only with a budget.
    pub(super) fn out_of_time(&mut self) -> bool {
        if self.run.aborted {
            return true;
        }
        if self.stop.load(Ordering::Relaxed) {
            self.run.aborted = true;
            return true;
        }
        if self.limits.infinite {
            return false;
        }
        if let Some(n) = self.limits.nodes
            && self.reported_nodes() >= n
            && !self.owes_first_line()
        {
            self.run.aborted = true;
            return true;
        }
        if self.run.nodes & (CLOCK_INTERVAL - 1) == 0 {
            // On the existing interval, so a hit does not wait for the iteration's end. Where a fresh
            // search with the same times would not have started the iteration running, its last
            // completed one answers.
            if self.absorb_ponder_hit() && !self.would_have_started() {
                self.run.aborted = true;
                return true;
            }
            if let Some(b) = self.clock.budget
                && self.elapsed_ms() >= b.moved(self.clock.hit_at).hard
            {
                self.run.aborted = true;
                return true;
            }
        }
        false
    }

    /// Helpers can spend a group's node count before its primary has a line, so the primary answers
    /// from its first completed iteration whatever the count says.
    fn owes_first_line(&self) -> bool {
        self.shared_nodes.is_some() && self.worker_index == 0 && self.run.completed_depth == 0
    }

    /// The clock and the record are kept and the deadlines move by the time pondered, so every
    /// decision after the hit is a fresh search's over the same times. True when it absorbs one.
    pub(super) fn absorb_ponder_hit(&mut self) -> bool {
        if !self.clock.pondering {
            return false;
        }
        let Some(at) = self.ponder_hit.and_then(PonderHit::received) else {
            return false;
        };
        self.clock.pondering = false;
        let pondered = at.saturating_duration_since(self.clock.start).as_millis();
        self.clock.hit_at = u64::try_from(pondered).unwrap_or(u64::MAX);
        self.clock.budget = self.clock.budget_on_hit;
        true
    }

    /// The decisions skipped while pondering, taken in order at each completed iteration as a
    /// fresh search with the same times takes them, so the first refusal stops it. With none, the
    /// iteration running is the first and goes on.
    pub(super) fn would_have_started(&self) -> bool {
        let Some(b) = self.clock.budget else {
            return true;
        };
        let (times, roots) = (&self.run.iterations, &self.run.roots);
        // Matched from the last: each time has its iteration's root, which may follow older ones.
        let older = roots.len().saturating_sub(times.len());
        (1..=times.len()).all(|k| {
            let roots = &roots[..older + k];
            time::starts_another(
                &self.limits,
                b,
                &times[..k],
                run_of(roots),
                self.drop_scale_of(roots),
                self.clock.hit_at,
            )
        })
    }

    /// Completed iterations in a row ending on the last one's move, counting it. Derived from
    /// [`Search::iteration_roots`], so the two cannot disagree.
    #[must_use]
    pub fn stable_iterations(&self) -> usize {
        run_of(&self.run.roots)
    }

    /// Thousandths of the soft budget the iteration scores earn, read in place from the tail of
    /// [`Search::iteration_roots`] the rule compares. A root with one move to search has no other
    /// move to find, so it is not stretched.
    #[must_use]
    pub fn drop_scale(&self) -> u64 {
        self.drop_scale_of(&self.run.roots)
    }

    /// The same for the first iterations only, as the rule read them when the last of these
    /// completed.
    fn drop_scale_of(&self, roots: &[(Move, Score)]) -> u64 {
        if self.run.root_count == 1 {
            return 1000;
        }
        let tail = &roots[roots.len().saturating_sub(time::DROP_WINDOW + 1)..];
        let mut scores: [Score; time::DROP_WINDOW + 1] = [DRAW; time::DROP_WINDOW + 1];
        for (slot, &(_, s)) in scores.iter_mut().zip(tail) {
            *slot = s;
        }
        time::drop_scale(&scores[..tail.len()])
    }

    /// Under `infinite` or an unhit ponder, both of which mean do not answer until told. A hit is a
    /// telling too: a ponder that ran out of iterations before it would otherwise never move.
    pub(super) fn wait_if_open_ended(&mut self) {
        while (self.limits.infinite || self.clock.pondering) && !self.stop_requested() {
            self.absorb_ponder_hit();
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// Completed iterations in a row ending on the last one's move, counting it.
fn run_of(roots: &[(Move, Score)]) -> usize {
    let Some(&(last, _)) = roots.last() else {
        return 0;
    };
    roots.iter().rev().take_while(|&&(m, _)| m == last).count()
}

#[cfg(test)]
mod tests {
    use super::PonderHit;
    use crate::position::Position;
    use crate::score;
    use crate::score::Score;
    use crate::score::points;
    use crate::search::{CLOCK_INTERVAL, Limits, Search};
    use crate::time::{self, Budget};
    use crate::transposition_table::Table;
    use cadence_core::position::Board;
    use cadence_core::{Colour, Move, START_FEN, generate_legal, parse_uci};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::Duration;

    fn member<'a>(
        stop: &'a AtomicBool,
        tt: &'a Table,
        slots: &'a [AtomicU64],
        worker_index: usize,
    ) -> Search<'a> {
        let mut search = Search::new(stop, tt);
        search.set_limits(Limits {
            nodes: Some(100),
            ..Limits::default()
        });
        search.set_parallel(worker_index, slots);
        search
    }

    /// A third worker has spent the limit; only the primary still owes a line, and the hard
    /// deadline and the stop flag end it all the same.
    #[test]
    fn a_spent_node_limit_holds_back_only_a_primary_without_a_line() {
        let stop = AtomicBool::new(false);
        let tt = Table::new(1).expect("a one mebibyte table");
        let slots: Vec<AtomicU64> = (0..3).map(|_| AtomicU64::new(0)).collect();
        slots[2].store(1_000, Ordering::Relaxed);

        let mut alone = Search::new(&stop, &tt);
        alone.set_limits(Limits {
            nodes: Some(100),
            ..Limits::default()
        });
        alone.run.nodes = 100;
        assert!(alone.out_of_time(), "one thread stops at the limit");

        let mut helper = member(&stop, &tt, &slots, 1);
        assert!(helper.out_of_time(), "a helper stops");

        let mut primary = member(&stop, &tt, &slots, 0);
        primary.run.nodes = 1;
        assert!(!primary.out_of_time(), "the primary owes its first line");
        primary.run.completed_depth = 1;
        assert!(primary.out_of_time(), "and stops once it has one");

        let mut clocked = member(&stop, &tt, &slots, 0);
        clocked.clock.budget = Some(Budget { soft: 0, hard: 0 });
        clocked.run.nodes = CLOCK_INTERVAL;
        assert!(clocked.out_of_time(), "a hard deadline still ends it");

        stop.store(true, Ordering::Relaxed);
        let mut stopped = member(&stop, &tt, &slots, 0);
        assert!(stopped.out_of_time(), "so does stop");
    }

    /// Five completed iterations on one move, the last 100 centipawns under the four before it.
    const FALLING: [Score; 5] = [points(30), points(30), points(30), points(30), points(-70)];

    /// The same run with nothing lost.
    const STEADY: [Score; 5] = [points(30); 5];

    /// The king's one move takes the queen giving check.
    const ONE_MOVE: &str = "k7/8/8/8/8/8/1q6/K7 w - - 0 1";

    /// Sudden death, whose hard budget is three times the soft one, so a stretch has room under it.
    fn clock() -> Limits {
        Limits::parse("wtime 6000 btime 6000".split_whitespace())
    }

    fn budget() -> Budget {
        time::budget(&clock(), Colour::White).expect("a clock gives a budget")
    }

    /// What the five-iteration run is allowed before any stretch.
    fn steady_soft(b: Budget) -> u64 {
        time::soft_for_run(&clock(), b, FALLING.len())
    }

    /// As if the completed iterations scored `scores` on one move and ended at `ladder`, under
    /// `b`.
    fn record(search: &mut Search<'_>, scores: &[Score], ladder: &[u64], b: Budget) {
        search.run.roots = scores.iter().map(|&s| (Move::NULL, s)).collect();
        search.run.iterations = ladder.to_vec();
        search.clock.budget = Some(b);
    }

    /// Searched to depth two with `only` the root's one move where given, then given a falling
    /// score at the steady soft budget.
    fn searched_then_fallen<'a>(
        stop: &'a AtomicBool,
        tt: &'a Table,
        fen: &str,
        only: Option<&str>,
    ) -> Search<'a> {
        let mut search = Search::new(stop, tt);
        search.set_limits(Limits::depth(2));
        let board = Board::from_fen(fen).expect("a position");
        if let Some(uci) = only {
            let mv = parse_uci(&generate_legal(&board), uci).expect("a legal move");
            search.set_root_filter(&[mv]);
        }
        search.run(&mut Position::new(board), &mut std::io::sink());
        let b = budget();
        record(&mut search, &FALLING, &[steady_soft(b)], b);
        search
    }

    /// The steady run has spent its soft budget and stops; the same times after a falling score go
    /// on, the next iteration predicted inside the hard budget.
    #[test]
    fn a_falling_score_starts_an_iteration_a_steady_one_does_not() {
        let stop = AtomicBool::new(false);
        let tt = Table::new(1).expect("a one mebibyte table");
        let mut search = Search::new(&stop, &tt);
        search.set_limits(clock());
        let b = budget();
        let soft = steady_soft(b);
        let ladder = [soft / 2, soft * 7 / 10, soft];
        assert!(
            time::another_iteration_fits(&ladder, b),
            "{ladder:?} under {b:?}"
        );

        record(&mut search, &STEADY, &ladder, b);
        assert_eq!(
            search.drop_scale(),
            1000,
            "a steady score stretches nothing"
        );
        assert!(
            !search.would_have_started(),
            "a steady score at {soft} ms of {b:?}"
        );

        record(&mut search, &FALLING, &ladder, b);
        assert!(search.drop_scale() > 1000, "a fall of 100 stretches");
        assert!(
            search.would_have_started(),
            "a falling score at {soft} ms of {b:?}"
        );
    }

    /// However far the score has fallen, an iteration predicted to pass the hard budget is not
    /// started, even inside the soft budget.
    #[test]
    fn the_prediction_stops_a_falling_score() {
        let stop = AtomicBool::new(false);
        let tt = Table::new(1).expect("a one mebibyte table");
        let mut search = Search::new(&stop, &tt);
        search.set_limits(clock());
        let b = budget();
        let elapsed = steady_soft(b) / 2;
        let ladder = [elapsed / 100, elapsed / 10, elapsed];
        assert!(
            !time::another_iteration_fits(&ladder, b),
            "{ladder:?} under {b:?}"
        );

        record(
            &mut search,
            &[points(30), points(30), points(30), points(30), points(-500)],
            &ladder,
            b,
        );
        assert_eq!(search.drop_scale(), time::DROP_SCALE_MAX);
        assert!(
            !search.would_have_started(),
            "the largest stretch started {ladder:?} under {b:?}"
        );
    }

    /// The scores of the last search are gone when the next begins, so it starts with no drop.
    #[test]
    fn a_reused_search_starts_with_no_drop() {
        let stop = AtomicBool::new(false);
        let tt = Table::new(1).expect("a one mebibyte table");
        let mut search = Search::new(&stop, &tt);
        search.set_limits(Limits::depth(1));
        let b = budget();
        record(&mut search, &FALLING, &[steady_soft(b)], b);
        assert!(search.drop_scale() > 1000, "the drop a last search left");

        let board = Board::from_fen(START_FEN).expect("the start position");
        search.run(&mut Position::new(board), &mut std::io::sink());
        assert_eq!(
            search.iteration_roots().len(),
            1,
            "{:?}",
            search.iteration_roots()
        );
        assert_eq!(
            search.drop_scale(),
            1000,
            "the last search's drop carried over"
        );
    }

    /// The scores pondered survive the hit on purpose, and the decision taken at it stretches the
    /// budget by them.
    #[test]
    fn a_hit_decides_on_the_scores_pondered() {
        let stop = AtomicBool::new(false);
        let hit = PonderHit::new();
        hit.hit();
        let tt = Table::new(1).expect("a one mebibyte table");
        let ponder = Limits::parse("ponder wtime 6000 btime 6000".split_whitespace());
        let b = time::hit_budget(&ponder, Colour::White).expect("a ponder with a clock");
        let mut search = Search::new(&stop, &tt);
        search.set_limits(ponder);
        search.set_ponder_hit(&hit);
        search.clock.pondering = true;
        search.clock.budget_on_hit = Some(b);
        search.run.roots = FALLING.iter().map(|&s| (Move::NULL, s)).collect();

        assert!(search.absorb_ponder_hit(), "a hit read is absorbed");
        assert_eq!(search.clock.budget, Some(b), "the hit brought its budget");
        assert_eq!(
            search.iteration_roots().len(),
            FALLING.len(),
            "the hit kept the scores"
        );
        // Spent to the steady soft budget after the time pondered, where a steady score stops.
        let ladder = [steady_soft(b) + search.clock.hit_at];
        search.run.iterations = ladder.to_vec();
        assert!(
            search.would_have_started(),
            "the pondered fall at {ladder:?}"
        );

        search.run.roots = STEADY.iter().map(|&s| (Move::NULL, s)).collect();
        assert!(
            !search.would_have_started(),
            "a steady ponder at {ladder:?}"
        );
    }

    /// Each worker of a group decides on its own scores, so a helper's steady run neither stops the
    /// primary's falling one nor is stretched by it.
    #[test]
    fn the_primary_decides_on_its_own_scores() {
        let stop = AtomicBool::new(false);
        let tt = Table::new(1).expect("a one mebibyte table");
        let slots: Vec<AtomicU64> = (0..2).map(|_| AtomicU64::new(0)).collect();
        let b = budget();
        let ladder = [steady_soft(b)];
        let mut primary = member(&stop, &tt, &slots, 0);
        let mut helper = member(&stop, &tt, &slots, 1);
        record(&mut primary, &FALLING, &ladder, b);
        record(&mut helper, &STEADY, &ladder, b);
        slots[1].store(1_000_000, Ordering::Relaxed);

        assert!(
            primary.would_have_started(),
            "the helper's run stopped the primary"
        );
        assert!(
            !helper.would_have_started(),
            "the primary's fall stretched the helper"
        );
    }

    /// With one legal move there is no other move to find, so a falling score earns no stretch.
    #[test]
    fn one_legal_move_is_not_stretched() {
        let stop = AtomicBool::new(false);
        let tt = Table::new(1).expect("a one mebibyte table");
        let board = Board::from_fen(ONE_MOVE).expect("the position");
        assert_eq!(generate_legal(&board).len(), 1, "{ONE_MOVE} has one move");
        let search = searched_then_fallen(&stop, &tt, ONE_MOVE, None);
        assert_eq!(
            search.drop_scale(),
            1000,
            "one legal move stretched by a fall"
        );
        assert!(!search.would_have_started(), "one legal move went on");
    }

    /// `searchmoves` with one move leaves the root one move to search, so it is not stretched
    /// either; with every move the same fall is.
    #[test]
    fn one_searchmoves_move_is_not_stretched() {
        let stop = AtomicBool::new(false);
        let tt = Table::new(1).expect("a one mebibyte table");
        let every = searched_then_fallen(&stop, &tt, START_FEN, None);
        assert!(every.drop_scale() > 1000, "every move and a fall of 100");
        assert!(
            every.would_have_started(),
            "every move went on after a fall"
        );

        let one = searched_then_fallen(&stop, &tt, START_FEN, Some("e2e4"));
        assert_eq!(
            one.drop_scale(),
            1000,
            "one searchmoves move stretched by a fall"
        );
        assert!(!one.would_have_started(), "one searchmoves move went on");
    }

    /// A hit is timed from when its line was read, however late the search reads it.
    #[test]
    fn a_hit_is_timed_from_when_it_was_received() {
        let stop = AtomicBool::new(false);
        let tt = Table::new(1).expect("a one mebibyte table");
        let ponder = Limits::parse("ponder wtime 6000 btime 6000".split_whitespace());
        let hit = PonderHit::new();
        let mut search = Search::new(&stop, &tt);
        search.set_limits(ponder);
        search.clock.begin(&ponder, Colour::White);
        search.set_ponder_hit(&hit);
        hit.hit_at(search.clock.start + Duration::from_millis(40));
        std::thread::sleep(Duration::from_millis(100));
        assert!(search.absorb_ponder_hit(), "a hit read is absorbed");
        assert_eq!(
            search.clock.hit_at, 40,
            "the hit was timed when the search read it"
        );
    }

    /// The third iteration's prediction is past the moved hard deadline, so a fresh search stops
    /// there, though the last completed iteration alone would go on.
    #[test]
    fn a_hit_replays_every_completed_iteration() {
        let stop = AtomicBool::new(false);
        let tt = Table::new(1).expect("a one mebibyte table");
        let b = Budget {
            soft: 2_000,
            hard: 6_000,
        };
        let mut search = Search::new(&stop, &tt);
        search.set_limits(clock());
        search.clock.hit_at = 1_500;
        let refused = [10, 20, 1_000, 1_010];
        record(&mut search, &[score::DRAW; 4], &refused, b);
        assert!(
            time::starts_another(&clock(), b, &refused, 4, 1000, 1_500),
            "the last iteration alone goes on"
        );
        assert!(
            !search.would_have_started(),
            "the third iteration of {refused:?} would not have started the fourth"
        );
        let steady = [10, 20, 60, 180];
        record(&mut search, &[score::DRAW; 4], &steady, b);
        assert!(search.would_have_started(), "every iteration of {steady:?}");
    }

    /// The fresh search a hit stands for, stepped iteration by iteration over the same times, its
    /// deadlines moved by the time pondered: whether it starts the iteration after the last.
    fn fresh_goes_on(
        limits: &Limits,
        b: Budget,
        ladder: &[u64],
        roots: &[(Move, Score)],
        offset: u64,
    ) -> bool {
        let moved = b.moved(offset);
        (1..=ladder.len()).all(|k| {
            let last = roots[k - 1].0;
            let run = roots[..k].iter().rev().take_while(|r| r.0 == last).count();
            let scores: Vec<Score> = roots[..k].iter().map(|r| r.1).collect();
            let soft = time::soft_for_run(limits, b, run);
            let soft = time::soft_for_drop(limits, b, soft, time::drop_scale(&scores)) + offset;
            ladder[k - 1] < soft && time::another_iteration_fits(&ladder[..k], moved)
        })
    }

    /// Every hit is checked against that fresh search: at a boundary, inside an iteration, past the
    /// soft budget and near the hard one, under each kind of clock.
    #[test]
    fn a_hit_decides_as_a_fresh_search_stepping_through_the_same_iterations() {
        let stop = AtomicBool::new(false);
        let tt = Table::new(1).expect("a one mebibyte table");
        let board = Board::from_fen(START_FEN).expect("the start position");
        let legal = generate_legal(&board);
        let (a, z) = (legal.as_slice()[0], legal.as_slice()[1]);
        let roots = [
            (a, points(30)),
            (a, points(30)),
            (z, points(30)),
            (z, points(-70)),
            (z, points(-70)),
            (a, points(0)),
            (a, points(40)),
            (a, points(-200)),
        ];
        let ladders: [&[u64]; 3] = [
            &[4, 11, 30, 85, 240, 700, 2_000, 5_600],
            &[10, 20, 1_000, 1_010, 1_030, 4_000],
            &[2, 3, 200, 210, 220, 3_000],
        ];
        let clocks = [
            "wtime 6000 btime 6000",
            "wtime 6000 btime 6000 winc 100 binc 100",
            "wtime 6000 btime 6000 movestogo 5",
            "movetime 500",
        ];
        let mut checked = 0;
        for spec in clocks {
            let clocked = Limits::parse(spec.split_whitespace());
            let ponder = Limits {
                ponder: true,
                ..clocked
            };
            let b = time::hit_budget(&ponder, Colour::White).expect("a ponder with a clock");
            for ladder in ladders {
                let mut offsets: Vec<u64> = ladder.to_vec();
                offsets.extend(ladder.windows(2).map(|w| u64::midpoint(w[0], w[1])));
                offsets.extend([b.soft + 50, b.hard.saturating_sub(5), b.hard + 400]);
                for offset in offsets {
                    let done = ladder.iter().take_while(|&&t| t <= offset).count();
                    if done == 0 {
                        continue;
                    }
                    let hit = PonderHit::new();
                    let mut search = Search::new(&stop, &tt);
                    search.set_limits(ponder);
                    search.set_ponder_hit(&hit);
                    search.clock.pondering = true;
                    search.clock.budget_on_hit = Some(b);
                    search.run.iterations = ladder[..done].to_vec();
                    search.run.roots = roots[..done].to_vec();
                    hit.hit_at(search.clock.start + Duration::from_millis(offset));
                    assert!(search.absorb_ponder_hit(), "a hit read is absorbed");
                    let at = format!("`{spec}`, {ladder:?} hit at {offset} ms");
                    assert_eq!(search.clock.hit_at, offset, "{at}: timed");
                    assert_eq!(
                        search
                            .clock
                            .budget
                            .map(|b| b.moved(search.clock.hit_at).hard),
                        Some(offset + b.hard),
                        "{at}: the hard deadline"
                    );
                    assert_eq!(
                        search.would_have_started(),
                        fresh_goes_on(&clocked, b, &ladder[..done], &roots[..done], offset),
                        "{at}"
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 100, "{checked} hits checked");
    }
}
