// SPDX-License-Identifier: GPL-3.0-or-later

//! Starting and joining a `go`'s search threads: the primary alone, or with helpers that share
//! only the table.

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
use crate::tt::Table;
use crate::tune::Tunables;

/// Only the primary reports and chooses; helpers start from rotated root orders and reach each
/// other only through the lockless table.
pub(super) struct ParallelGo<'a> {
    pub(super) board: &'a mut Position,
    pub(super) limits: Limits,
    pub(super) received: Instant,
    pub(super) stop: &'a Arc<AtomicBool>,
    /// Given to every worker: a helper without it ponders all search long, and a primary without it
    /// never answers a `ponderhit`.
    pub(super) ponder_hit: &'a Arc<PonderHit>,
    pub(super) tt: &'a Arc<Table>,
    pub(super) chess960: bool,
    pub(super) threads: usize,
    pub(super) multipv: usize,
    /// Helpers never carry it: they report nothing, so a level on one buys a worse tree and no
    /// different move.
    pub(super) level: Option<level::Policy>,
    pub(super) tunables: Tunables,
    pub(super) root_filter: &'a [Move],
    pub(super) tables: Option<&'a Arc<Tables>>,
    /// The root's ranking settled the result, so no thread probes below it.
    pub(super) decided: bool,
    /// Only the primary reports, so only it is given what the tables read at the root.
    pub(super) rank: Option<Rank>,
    /// One set per thread, the primary's first; each worker searches with its own, moved to it and
    /// back without a replacement being built.
    pub(super) learned: &'a mut Vec<Learned>,
    /// The primary publishes each iteration's move to it and writes through it.
    pub(super) answer: &'a Answer,
}

/// What every search a `go` starts is given alike, written once so no helper can miss a setting.
/// The standing, the learned tables, the worker's index and the root's rank stay with each site.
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

/// One thread, which reports and samples a level's move itself.
pub(super) fn single_search(go: ParallelGo<'_>) -> (Move, Vec<Move>) {
    let ParallelGo {
        board,
        limits,
        received,
        stop,
        ponder_hit,
        tt,
        chess960,
        multipv,
        level,
        tunables,
        root_filter,
        tables,
        decided,
        rank,
        learned,
        answer,
        ..
    } = go;
    let mut out = Gated {
        answer,
        out: std::io::stdout(),
    };
    let given = Given {
        limits,
        received,
        chess960,
        multipv,
        level,
        tunables,
        decided,
    };
    let mut search = Search::new(stop, tt);
    search.set_standing(&answer.standing);
    search.swap_learned(&mut learned[0]);
    given.apply(&mut search, ponder_hit, root_filter, tables.map(|t| &**t));
    search.set_root_rank(rank);
    let mut best = search.run(board, &mut out);
    if let Some(policy) = level {
        best = search.sample(policy, board, &mut out);
    }
    search.swap_learned(&mut learned[0]);
    (best, search.pv().to_vec())
}

/// The generation advances once here, not per worker; the shared node slots keep `nodes` and `nps`
/// about the group.
pub(super) fn parallel_search(go: ParallelGo<'_>) -> (Move, Vec<Move>) {
    let ParallelGo {
        board,
        limits,
        received,
        stop,
        ponder_hit,
        tt,
        chess960,
        threads,
        multipv,
        level,
        tunables,
        root_filter,
        tables,
        decided,
        rank,
        learned,
        answer,
    } = go;
    tt.new_search();
    let began = Instant::now();
    let given = Given {
        limits,
        received,
        chess960,
        multipv,
        level,
        tunables,
        decided,
    };
    let nodes: Arc<[AtomicU64]> = (0..threads)
        .map(|_| AtomicU64::new(0))
        .collect::<Vec<_>>()
        .into();
    let mut helpers = Vec::with_capacity(threads.saturating_sub(1));
    // Moved out by value, the vector keeping its buffer, so the sets are pushed back without a
    // reallocation.
    for (worker_index, mut helper_learned) in (1..threads).zip(learned.drain(1..)) {
        let mut helper_board = board.fork();
        let helper_stop = Arc::clone(stop);
        let helper_ponder_hit = Arc::clone(ponder_hit);
        let helper_tt = Arc::clone(tt);
        let helper_nodes = Arc::clone(&nodes);
        let helper_filter = root_filter.to_vec();
        let helper_tables = tables.cloned();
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
                let done = began.elapsed();
                search.swap_learned(&mut helper_learned);
                (helper_learned, done)
            });
        match result {
            Ok(helper) => helpers.push(helper),
            Err(e) => say(format_args!(
                "info string go: could not start helper {worker_index}: {e}"
            )),
        }
    }

    let mut out = Gated {
        answer,
        out: std::io::stdout(),
    };
    let mut search = Search::new(stop, tt);
    search.set_standing(&answer.standing);
    search.swap_learned(&mut learned[0]);
    given.apply(&mut search, ponder_hit, root_filter, tables.map(|t| &**t));
    search.set_parallel(0, &nodes);
    search.set_root_rank(rank);
    #[cfg(feature = "counters")]
    report_given(0, &search);
    let mut best = search.run_in_current_generation(board, &mut out);
    if let Some(policy) = level {
        best = search.sample(policy, board, &mut out);
    }
    let pv = search.pv().to_vec();
    search.swap_learned(&mut learned[0]);

    let main_done = began.elapsed();
    // Helpers check the flag at every node, so this is the whole shutdown.
    stop.store(true, Ordering::Relaxed);
    let mut helper_done = Vec::new();
    // A helper that failed to start or panicked took its set with it: the sets after it move down a
    // thread, and the next `go` pads the last with an empty one.
    for helper in helpers {
        if let Ok((returned, done)) = helper.join() {
            learned.push(returned);
            helper_done.push(done.as_micros().to_string());
        }
    }
    // Scratch reading: when the primary and each helper returned, in microseconds from the start.
    say(format_args!(
        "info string helperidle main {} helpers {}",
        main_done.as_micros(),
        helper_done.join(" ")
    ));
    (best, pv)
}

/// Test builds only: what a thread's search holds as it starts, so a gate can hold every helper to
/// the primary. The learned tables go on a line of their own, which differs by thread.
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
