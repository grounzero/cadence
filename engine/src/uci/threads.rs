// SPDX-License-Identifier: GPL-3.0-or-later

//! Starts and joins the search threads of one `go`: the primary alone, or the primary and helpers,
//! which share what they find only through the table.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use cadence_core::Move;

use super::answer::{Answer, Gated};
use super::say::say;
use crate::level;
use crate::position::Position;
use crate::search::search_thread;
use crate::search::{Learned, Limits, PonderHit, Search};
use crate::syzygy::{Rank, Tables};
use crate::transposition_table::Table;
use crate::tune::Tunables;

/// Only the primary reports and chooses the move. Helpers search the same position with the root's
/// moves in another order, and what they find reaches the others only through the table.
pub(super) struct ParallelGo<'a> {
    pub(super) board: &'a mut Position,
    pub(super) limits: Limits,
    pub(super) received: Instant,
    pub(super) stop: &'a Arc<AtomicBool>,
    /// Every thread must have it. A helper without it would ponder until its search ended, and a
    /// primary without it would never answer a `ponderhit`.
    pub(super) ponder_hit: &'a Arc<PonderHit>,
    pub(super) tt: &'a Arc<Table>,
    pub(super) chess960: bool,
    pub(super) threads: usize,
    pub(super) multipv: usize,
    /// A level always searches on one thread, so there are no helpers when this is set.
    pub(super) level: Option<level::Policy>,
    pub(super) tunables: Tunables,
    pub(super) root_filter: &'a [Move],
    pub(super) tables: Option<&'a Arc<Tables>>,
    /// The tables ranked the root's moves by distance, so no thread probes them below it.
    pub(super) decided: bool,
    /// What the tables read at the root, given to the primary alone because only the primary
    /// reports.
    pub(super) rank: Option<Rank>,
    /// One set of histories for each thread, the primary's first. Each thread searches with its
    /// own, which is moved to it and back so that no new set has to be built.
    pub(super) learned: &'a mut Vec<Learned>,
    /// The primary writes its output through this, and leaves the best move of each finished depth
    /// in it.
    pub(super) answer: &'a Answer,
}

/// The settings that every search of a `go` shares, applied in one place so that no helper can miss
/// one. What differs between threads is set where each search is started.
#[derive(Clone, Copy)]
struct Given {
    limits: Limits,
    received: Instant,
    chess960: bool,
    multipv: usize,
    level: Option<level::Policy>,
    tunables: Tunables,
    decided: bool,
}

impl Given {
    fn of(go: &ParallelGo<'_>) -> Given {
        Given {
            limits: go.limits,
            received: go.received,
            chess960: go.chess960,
            multipv: go.multipv,
            level: go.level,
            tunables: go.tunables,
            decided: go.decided,
        }
    }

    fn apply<'a>(
        self,
        search: &mut Search<'a>,
        ponder_hit: &'a PonderHit,
        root_filter: &[Move],
        tables: Option<&'a Tables>,
    ) {
        search.set_limits(self.limits);
        search.set_clock_origin(self.received);
        search.set_ponder_hit(ponder_hit);
        search.set_chess960(self.chess960);
        search.set_lines(self.multipv, self.level);
        search.set_tunables(self.tunables);
        search.set_root_filter(root_filter);
        if let Some(tables) = tables {
            search.set_tables(tables, self.decided);
        }
    }
}

pub(super) fn single_search(mut go: ParallelGo<'_>) -> (Move, Vec<Move>) {
    go.tt.new_search();
    primary_search(&mut go, None)
}

/// The table's generation must be advanced once here and not by each thread, because all of them
/// are one search. The shared node counts make `nodes` and `nps` the whole group's.
pub(super) fn parallel_search(mut go: ParallelGo<'_>) -> (Move, Vec<Move>) {
    go.tt.new_search();
    let given = Given::of(&go);
    let threads = go.threads;
    let nodes: Arc<[AtomicU64]> = (0..threads)
        .map(|_| AtomicU64::new(0))
        .collect::<Vec<_>>()
        .into();
    let mut helpers = Vec::with_capacity(threads.saturating_sub(1));
    // Draining moves the sets out and leaves the vector its memory, so that pushing them back
    // allocates nothing.
    for (worker_index, mut helper_learned) in (1..threads).zip(go.learned.drain(1..)) {
        let mut helper_board = go.board.fork();
        let helper_stop = Arc::clone(go.stop);
        let helper_ponder_hit = Arc::clone(go.ponder_hit);
        let helper_tt = Arc::clone(go.tt);
        let helper_nodes = Arc::clone(&nodes);
        let helper_filter = go.root_filter.to_vec();
        let helper_tables = go.tables.cloned();
        let result = search_thread()
            .name(format!("search-helper-{worker_index}"))
            .spawn(move || {
                let mut sink = std::io::sink();
                let mut search = Search::new(&helper_stop, &helper_tt);
                search.swap_learned(&mut helper_learned);
                given.apply(
                    &mut search,
                    &helper_ponder_hit,
                    &helper_filter,
                    helper_tables.as_deref(),
                );
                search.set_parallel(worker_index, &helper_nodes);
                #[cfg(feature = "counters")]
                report_given(worker_index, &search);
                search.run_in_current_generation(&mut helper_board, &mut sink);
                search.swap_learned(&mut helper_learned);
                helper_learned
            });
        match result {
            Ok(helper) => helpers.push(helper),
            Err(e) => say(format_args!(
                "info string go: could not start helper {worker_index}: {e}"
            )),
        }
    }

    let answer = primary_search(&mut go, Some(&nodes));

    // Helpers read this flag at every node, so nothing more is needed to stop them.
    go.stop.store(true, Ordering::Relaxed);
    // A helper that failed to start or panicked took its set with it. The sets after it move down a
    // thread, and the next `go` fills the last place with an empty one.
    for helper in helpers {
        if let Ok(returned) = helper.join() {
            go.learned.push(returned);
        }
    }
    answer
}

/// One thread and many both come through here, so that they cannot be given different settings. The
/// caller must have advanced the table's generation.
fn primary_search(go: &mut ParallelGo<'_>, nodes: Option<&[AtomicU64]>) -> (Move, Vec<Move>) {
    let mut out = Gated {
        answer: go.answer,
        out: std::io::stdout(),
    };
    let mut search = Search::new(go.stop, go.tt);
    search.set_standing(&go.answer.standing);
    search.swap_learned(&mut go.learned[0]);
    let tables = go.tables.map(|t| &**t);
    Given::of(go).apply(&mut search, go.ponder_hit, go.root_filter, tables);
    if let Some(nodes) = nodes {
        search.set_parallel(0, nodes);
    }
    search.set_root_rank(go.rank.take());
    #[cfg(feature = "counters")]
    report_given(0, &search);
    let mut best = search.run_in_current_generation(go.board, &mut out);
    if let Some(policy) = go.level {
        best = search.sample(policy, go.board, &mut out);
    }
    let pv = search.pv().to_vec();
    search.swap_learned(&mut go.learned[0]);
    (best, pv)
}

/// For test builds only: prints what a thread's search starts with, so that a test can hold every
/// helper to the primary. The histories have a line of their own because they differ between
/// threads.
#[cfg(feature = "counters")]
fn report_given(worker_index: usize, search: &Search<'_>) {
    say(format_args!(
        "info string search thread {worker_index} given {:?} {:?} filter {:?} probes {}",
        search.limits(),
        search.given_tunables(),
        search.root_filter(),
        search.probes()
    ));
    say(format_args!(
        "info string search learned {worker_index} {:?}",
        search.learned_written()
    ));
}
