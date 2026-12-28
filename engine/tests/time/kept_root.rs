// SPDX-License-Identifier: GPL-3.0-or-later

//! A search keeps the root move and score of every completed iteration. The time rules read them to
//! see how long the move has stood and how far the score has fallen.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cadence_core::position::Board;
use cadence_core::{Colour, START_FEN, generate_legal};
use cadence_engine::position::Position;
use cadence_engine::search::Limits;
use cadence_engine::time::{Budget, budget};
use cadence_engine::transposition_table::Table;

use super::{HASH_MB, assert_the_run_is_the_trailing_one, searched};
use crate::support::{self, Engine, HEDGEHOG};

/// Recording these reads no clock, so it is done under every limit, where the iterations' times are
/// not.
#[test]
fn the_root_of_every_completed_iteration_is_recorded() {
    searched(HEDGEHOG, Limits::depth(6), |s, _| {
        assert_eq!(s.completed_depth(), 6);
        assert_eq!(
            s.iteration_roots().len(),
            6,
            "six iterations: {:?}",
            s.iteration_roots()
        );
        assert!(
            s.iterations_ms().is_empty(),
            "a depth limit read the clock: {:?}",
            s.iterations_ms()
        );
    });

    let mut limits = Limits::depth(6);
    limits.movetime = Some(30_000);
    searched(HEDGEHOG, limits, |s, _| {
        assert_eq!(
            s.iteration_roots().len(),
            s.completed_depth() as usize,
            "{} entries for {} iterations",
            s.iteration_roots().len(),
            s.completed_depth()
        );
    });
}

/// An entry written before the stop is checked, or for an iteration cut short, would differ from
/// what the search returns.
#[test]
fn the_last_entry_is_what_the_search_returns() {
    for limits in [Limits::depth(7), {
        let mut l = Limits::depth(7);
        l.movetime = Some(30_000);
        l
    }] {
        searched(HEDGEHOG, limits, |s, best| {
            assert_eq!(
                s.iteration_roots().last(),
                Some(&(best, s.reported_score())),
                "the last entry is not the move returned: {:?}",
                s.iteration_roots()
            );
        });
    }
}

/// Under `infinite` only a stop ends the search, so the iteration running then is always cut short.
/// The test needs one to have been completed first.
#[test]
fn an_abandoned_iteration_leaves_no_entry() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(HASH_MB).expect("a table");
    let mut board = Position::new(Board::from_fen(HEDGEHOG).expect("the middlegame position"));
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(500));
            stop.store(true, Ordering::Relaxed);
        });
        let mut s = support::search(Limits::infinite(), &stop, &tt);
        let best = s.run(&mut board, &mut std::io::sink());
        assert!(
            s.completed_depth() >= 1,
            "no iteration completed, so nothing was abandoned"
        );
        assert_eq!(
            s.iteration_roots().len(),
            s.completed_depth() as usize,
            "the abandoned iteration left an entry: {:?}",
            s.iteration_roots()
        );
        assert_eq!(
            s.iteration_roots().last(),
            Some(&(best, s.reported_score()))
        );
    });
}

/// The move played here is a fallback and no iteration's result. Counting it would claim that the
/// move had stood for an iteration.
#[test]
fn a_search_that_completes_no_iteration_keeps_nothing() {
    let stop = AtomicBool::new(true);
    let tt = Table::new(HASH_MB).expect("a table");
    let mut board = Position::new(Board::from_fen(HEDGEHOG).expect("the middlegame position"));
    let mut s = support::search(Limits::infinite(), &stop, &tt);
    let best = s.run(&mut board, &mut std::io::sink());
    assert_eq!(s.completed_depth(), 0);
    assert!(
        s.iteration_roots().is_empty(),
        "an iteration that did not complete was kept: {:?}",
        s.iteration_roots()
    );
    assert_eq!(s.stable_iterations(), 0);
    assert!(generate_legal(&board).iter().any(|m| m == best));
}

/// One legal move, so the root move cannot change and the run is every iteration.
const FORCED: &str = "7k/8/8/8/8/8/6q1/K7 w - - 0 1";

/// Code that returned the whole count would pass wherever the move never changed, so at least one
/// position here must change its move.
#[test]
fn the_run_counts_the_iterations_that_kept_the_move() {
    searched(FORCED, Limits::depth(6), |s, _| {
        assert_eq!(s.completed_depth(), 6);
        assert_eq!(s.stable_iterations(), 6, "{:?}", s.iteration_roots());
        assert_the_run_is_the_trailing_one(s);
    });

    let mut changed = Vec::new();
    for fen in [START_FEN, KIWIPETE, ENDING, HEDGEHOG] {
        searched(fen, Limits::depth(8), |s, _| {
            assert_the_run_is_the_trailing_one(s);
            assert!(s.stable_iterations() >= 1);
            if s.stable_iterations() < s.iteration_roots().len() {
                changed.push((fen, s.iteration_roots().to_vec()));
            }
        });
    }
    assert!(
        !changed.is_empty(),
        "no root move changed anywhere, so the run was never read short"
    );
}

/// This and the pawn ending below come from the bench's list, so they are positions the project
/// already searches.
const KIWIPETE: &str = "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1";

const ENDING: &str = "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1";

/// Cleared at the start of every search, so that a new position does not inherit how long another
/// position's move had stood.
#[test]
fn the_entries_do_not_survive_into_the_next_search() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(HASH_MB).expect("a table");
    let mut first = Position::new(Board::from_fen(HEDGEHOG).expect("the middlegame position"));
    let mut second = Position::new(Board::from_fen(FORCED).expect("the forced position"));
    let mut s = support::search(Limits::depth(6), &stop, &tt);
    s.run(&mut first, &mut std::io::sink());
    assert_eq!(s.iteration_roots().len(), 6);
    s.run(&mut second, &mut std::io::sink());
    assert_eq!(
        s.iteration_roots().len(),
        6,
        "the first search's entries are still there: {:?}",
        s.iteration_roots()
    );
    assert!(
        s.iteration_roots()
            .iter()
            .all(|&(m, _)| m == s.iteration_roots()[0].0),
        "the forced position kept more than one move: {:?}",
        s.iteration_roots()
    );
}

/// A `go ponder` carries a clock, but no move is wanted before `ponderhit` or `stop`, so that clock
/// must give it no budget.
#[test]
fn a_ponder_does_not_answer_on_its_own_budget() {
    let limits = Limits {
        ponder: true,
        time: [Some(60_000), Some(60_000)],
        ..Limits::default()
    };
    assert!(
        budget(&limits, Colour::White).is_none(),
        "a ponder was given a budget"
    );

    let parsed = Limits::parse("ponder wtime 60000 btime 60000 winc 600 binc 600".split(' '));
    assert!(parsed.ponder, "`ponder` did not parse");
    assert!(
        budget(&parsed, Colour::White).is_none(),
        "a parsed `go ponder` still took a budget from the clock"
    );

    // Through the binary: this clock would end an ordinary search within 100 ms, and the ponder
    // must still be running when `stop` arrives.
    let mut e = support::Engine::spawn();
    e.send("position startpos");
    e.send("go ponder wtime 200 btime 200");
    let seen = e.sync();
    assert!(
        !seen.iter().any(|l| l.starts_with("bestmove")),
        "the ponder answered before it was told to: {seen:?}"
    );
    e.send("stop");
    let out = e.read_until("bestmove ");
    assert!(
        out.last().is_some_and(|l| l.starts_with("bestmove ")),
        "no move after stop"
    );
    e.quit();

    // `ponderhit` must release it too, and it then answers on the clock that `go ponder` carried.
    let out = Engine::within(Duration::from_secs(20), || {
        let mut e = Engine::spawn();
        e.send("position startpos");
        e.sync();
        e.send("go ponder wtime 20000 btime 20000");
        let seen = e.sync();
        assert!(
            !seen.iter().any(|l| l.starts_with("bestmove")),
            "the ponder answered before the hit: {seen:?}"
        );
        e.send("ponderhit");
        let out = e.read_until("bestmove ");
        e.quit();
        out
    });
    assert!(
        out.last().is_some_and(|l| l.starts_with("bestmove ")),
        "no move after ponderhit: {out:?}"
    );
}

/// A search that misses the hit is answered for by the session's deadline watch, once the whole
/// hard budget is spent. That `bestmove` looks like any other, but the line before it says why.
fn assert_the_search_answered(out: &[String], hit: &str) {
    assert!(
        out.last().is_some_and(|l| l.starts_with("bestmove ")),
        "no move after {hit}: {out:?}"
    );
    assert!(
        !out.iter().any(|l| l.contains("held up")),
        "the session answered for the search after {hit}: {out:?}"
    );
}

/// With several threads too, the search that answers must be given the hit. A helper that missed
/// it would not show here, because the end of the main search stops every helper.
#[test]
fn a_ponderhit_is_answered_at_more_than_one_thread() {
    let out = Engine::within(Duration::from_secs(30), || {
        let mut e = Engine::spawn();
        e.send("setoption name Threads value 4");
        e.send("position startpos");
        e.sync();
        e.send("go ponder wtime 20000 btime 20000");
        let seen = e.sync();
        assert!(
            !seen.iter().any(|l| l.starts_with("bestmove")),
            "the ponder answered before the hit: {seen:?}"
        );
        e.send("ponderhit");
        let out = e.read_until("bestmove ");
        e.quit();
        out
    });
    assert_the_search_answered(&out, "a ponderhit at Threads=4");
}

/// A ponder that has finished its iterations waits to be told, and a hit that comes then must end
/// that wait.
#[test]
fn a_ponderhit_after_the_ponder_has_finished_is_answered() {
    for threads in [1, 2] {
        let out = Engine::within(Duration::from_secs(20), move || {
            let mut e = Engine::spawn();
            e.send(&format!("setoption name Threads value {threads}"));
            e.send("position startpos");
            e.sync();
            e.send("go ponder depth 1 wtime 20000 btime 20000");
            let seen = e.read_until("info depth 1 ");
            // By now the iterations are over and the search is only waiting, so it is the wait that
            // must take the hit in.
            std::thread::sleep(Duration::from_millis(200));
            assert!(
                !seen.iter().any(|l| l.starts_with("bestmove")),
                "the ponder answered before the hit: {seen:?}"
            );
            e.send("ponderhit");
            let out = e.read_until("bestmove ");
            e.quit();
            out
        });
        assert_the_search_answered(
            &out,
            &format!("a ponderhit on a finished ponder at Threads={threads}"),
        );
    }
}

/// After a hit `time` still counts from the `go`, as `nodes` does, so it includes the time
/// pondered. Two lines are read, in case the first was written before the search took the hit in.
#[test]
fn the_time_reported_after_a_ponderhit_counts_from_the_go() {
    const PONDERED_MS: u64 = 600;
    // A line read this soon after the hit may have been written before it.
    const SETTLED_MS: u64 = 50;

    let lines = Engine::within(Duration::from_secs(60), || {
        let mut e = Engine::spawn();
        e.send("position startpos");
        e.sync();
        e.send("go ponder wtime 600000 btime 600000");
        std::thread::sleep(Duration::from_millis(PONDERED_MS));
        e.sync();
        let hit = Instant::now();
        e.send("ponderhit");
        let mut lines = Vec::new();
        while lines.len() < 2 {
            let line = e.read_until("").pop().expect("a line");
            let since_hit = u64::try_from(hit.elapsed().as_millis()).unwrap_or(u64::MAX);
            assert!(!line.starts_with("bestmove "), "moved after {lines:?}");
            if line.starts_with("info depth ") && since_hit >= SETTLED_MS {
                lines.push((since_hit, info_time(&line)));
            }
        }
        e.send("stop");
        e.read_until("bestmove ");
        e.quit();
        lines
    });

    for (since_hit, reported) in lines {
        assert!(
            reported >= since_hit + PONDERED_MS / 2,
            "a line read {since_hit} ms after the hit reported time {reported}, which counts from \
             the hit and not from the go"
        );
    }
}

fn info_time(line: &str) -> u64 {
    let toks: Vec<&str> = line.split_whitespace().collect();
    toks.iter()
        .position(|t| *t == "time")
        .and_then(|at| toks.get(at + 1)?.parse().ok())
        .unwrap_or_else(|| panic!("no time in {line:?}"))
}

/// `budget` takes the overhead off a `movetime` and off a clock in two places, and a value that is
/// set must reach both.
#[test]
fn a_set_move_overhead_reaches_the_movetime_and_the_clock_paths() {
    let movetime = Limits {
        movetime: Some(500),
        move_overhead: Some(100),
        ..Limits::default()
    };
    assert_eq!(
        budget(&movetime, Colour::White),
        Some(Budget {
            soft: 400,
            hard: 400
        })
    );
    let clocked = Limits {
        time: [Some(2_600), Some(2_600)],
        move_overhead: Some(100),
        ..Limits::default()
    };
    assert_eq!(
        budget(&clocked, Colour::White),
        Some(Budget {
            soft: 100,
            hard: 300
        })
    );
}
