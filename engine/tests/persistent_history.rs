// SPDX-License-Identifier: GPL-3.0-or-later

//! What a search learns about quiet moves and about its evaluation is kept from one `go` to the
//! next within a game. It is emptied whenever the transposition table is, so that a new game starts
//! as a fresh engine would.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_engine::search::{Learned, Limits, Search};
use support::table;

/// Deep enough that every history table is written and that a different move order changes the node
/// count.
const DEPTH: u32 = 6;

/// The depth for the tests that run the engine as a separate process.
const UCI_DEPTH: u32 = 7;

/// White is mated, so a search returns right after `begin` and shows what `begin` cleared and what
/// it kept.
const MATED: &str = "rnb1kbnr/pppp1ppp/8/4p3/6Pq/5P2/PPPPP2P/RNBQKBNR w KQkq - 1 3";

/// Must be in the order that `Search::learned_written` and `Search::per_ply_written` report them.
const LEARNED: [&str; 3] = ["quiet", "continuation", "correction"];
const PER_PLY: [&str; 3] = ["killers", "frames", "evaluations"];

/// The transposition table is new each time, so only the histories could carry anything from one
/// search to the next.
fn fresh_nodes(fen: &str) -> u64 {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut search = support::search(Limits::depth(DEPTH), &stop, &tt);
    search.run(&mut support::position(fen), &mut Vec::new());
    assert_eq!(search.completed_depth(), DEPTH, "{fen}: depth not reached");
    search.nodes()
}

/// As [`fresh_nodes`], but with `learned` lent to the search.
fn nodes_with(fen: &str, learned: &mut Learned) -> u64 {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut search = support::search(Limits::depth(DEPTH), &stop, &tt);
    search.swap_learned(learned);
    search.run(&mut support::position(fen), &mut Vec::new());
    search.swap_learned(learned);
    assert_eq!(search.completed_depth(), DEPTH, "{fen}: depth not reached");
    search.nodes()
}

/// A game gives its tables to each search and takes them back, where the other tests lend them. The
/// second search shows that they came back, because it plays differently from the first.
#[test]
fn a_search_given_the_learned_tables_plays_as_one_that_is_lent_them() {
    let fen = support::standard_fen("kiwipete");
    let mut lent = Learned::new();
    let wanted = [nodes_with(&fen, &mut lent), nodes_with(&fen, &mut lent)];
    assert_eq!(
        wanted[0],
        fresh_nodes(&fen),
        "{fen}: empty tables differ from none"
    );
    assert_ne!(
        wanted[0], wanted[1],
        "{fen}: the learned tables change nothing"
    );
    let mut given = Learned::new();
    for nodes in wanted {
        let stop = AtomicBool::new(false);
        let tt = table();
        let mut search = Search::with_learned(&stop, &tt, given);
        search.set_limits(Limits::depth(DEPTH));
        search.run(&mut support::position(&fen), &mut Vec::new());
        assert_eq!(search.nodes(), nodes, "{fen}");
        given = search.into_learned();
    }
    given.clear();
    assert_eq!(nodes_with(&fen, &mut given), wanted[0], "{fen}: cleared");
}

/// `swap_learned` exchanges the two sets, so after the second call the search has its own empty
/// tables again.
#[test]
fn a_search_returns_what_it_learned_to_the_caller() {
    let fen = support::standard_fen("kiwipete");
    let mut learned = Learned::new();
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut board = support::position(&fen);
    let us = board.side_to_move();
    let mut search = support::search(Limits::depth(DEPTH), &stop, &tt);
    search.swap_learned(&mut learned);
    search.run(&mut board, &mut Vec::new());
    assert!(
        search.history().side(us).iter().any(|&v| v != 0),
        "{fen}: the search wrote no history"
    );
    search.swap_learned(&mut learned);
    assert!(
        search.history().side(us).iter().all(|&v| v == 0),
        "{fen}: the written history stayed with the search"
    );
}

/// `begin` clears a search's own tables but must leave lent ones as they are.
#[test]
fn a_search_given_learned_histories_starts_from_them() {
    let fen = support::standard_fen("kiwipete");
    let mut learned = Learned::new();
    let first = nodes_with(&fen, &mut learned);
    assert_eq!(first, fresh_nodes(&fen), "empty tables differ from none");
    let second = nodes_with(&fen, &mut learned);
    assert_ne!(
        second, first,
        "{fen}: the second search spent what an empty one does, so nothing carried over"
    );
}

/// `ucinewgame` clears every thread's set in this way.
#[test]
fn cleared_histories_search_as_a_fresh_engine_does() {
    let fen = support::standard_fen("kiwipete");
    let mut learned = Learned::new();
    nodes_with(&fen, &mut learned);
    learned.clear();
    assert_eq!(nodes_with(&fen, &mut learned), fresh_nodes(&fen));
}

/// Each table is checked by name, because a node count would not show which of them was lost.
#[test]
fn each_history_outlives_a_search_and_is_emptied_by_clear() {
    let fen = support::standard_fen("kiwipete");
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut learned = Learned::new();
    let mut first = support::search(Limits::depth(DEPTH), &stop, &tt);
    first.swap_learned(&mut learned);
    first.run(&mut support::position(&fen), &mut Vec::new());
    first.swap_learned(&mut learned);
    assert_eq!(
        first.learned_written(),
        [false; 3],
        "{fen}: a written table stayed with the search"
    );

    let mut later = support::search(Limits::depth(DEPTH), &stop, &tt);
    later.swap_learned(&mut learned);
    later.run(&mut support::position(MATED), &mut Vec::new());
    for (name, written) in LEARNED.iter().zip(later.learned_written()) {
        assert!(
            written,
            "{fen}: the {name} history did not come through a search and a later run's start"
        );
    }
    later.swap_learned(&mut learned);
    learned.clear();
    later.swap_learned(&mut learned);
    for (name, written) in LEARNED.iter().zip(later.learned_written()) {
        assert!(!written, "the {name} history survived `clear`");
    }
}

/// Once the lent set is handed back the search must stop treating its tables as lent, or it would
/// never clear its own.
#[test]
fn a_search_that_handed_its_tables_back_clears_its_own() {
    let fen = support::standard_fen("kiwipete");
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut search = support::search(Limits::depth(DEPTH), &stop, &tt);
    search.run(&mut support::position(&fen), &mut Vec::new());
    assert_eq!(
        search.learned_written(),
        [true; 3],
        "{fen}: the search wrote too little to tell"
    );
    let mut learned = Learned::new();
    search.swap_learned(&mut learned);
    search.swap_learned(&mut learned);
    search.run(&mut support::position(MATED), &mut Vec::new());
    assert_eq!(
        search.learned_written(),
        [false; 3],
        "the search kept its own tables through a start as if they were still lent"
    );
}

/// The killers, the move frames and the evaluations belong to one search, so they are cleared even
/// while the histories are lent.
#[test]
fn a_search_with_lent_tables_still_clears_its_per_ply_state() {
    let fen = support::standard_fen("kiwipete");
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut learned = Learned::new();
    let mut search = support::search(Limits::depth(DEPTH), &stop, &tt);
    search.swap_learned(&mut learned);
    search.run(&mut support::position(&fen), &mut Vec::new());
    for (name, written) in PER_PLY.iter().zip(search.per_ply_written()) {
        assert!(written, "{fen}: the search left no {name} to clear");
    }
    search.run(&mut support::position(MATED), &mut Vec::new());
    for (name, written) in PER_PLY.iter().zip(search.per_ply_written()) {
        assert!(
            !written,
            "the {name} outlived a run's start with tables lent"
        );
    }
    search.swap_learned(&mut learned);
}

/// Each thread has a set of its own, and every one must be kept for the next `go`, not only the
/// first thread's.
#[test]
fn every_thread_s_histories_come_back_for_the_next_go() {
    for threads in [1, 2] {
        let mut engine = support::Engine::spawn();
        for (before, written) in [
            (format!("setoption name Threads value {threads}"), false),
            ("isready".to_string(), true),
            ("ucinewgame".to_string(), false),
            ("setoption name Clear Hash".to_string(), false),
        ] {
            engine.send(&before);
            let wanted: Vec<String> = (0..threads)
                .map(|thread| format!("{thread} {:?}", [written; 3]))
                .collect();
            let mut held = Vec::new();
            // A second thread can start too late to learn anything from a short search.
            for deeper in [0, 2, 4] {
                engine.send("position startpos");
                engine.send(&format!("go depth {}", UCI_DEPTH + deeper));
                held = engine
                    .read_until("bestmove ")
                    .iter()
                    .filter_map(|l| l.strip_prefix("info string search learned "))
                    .map(str::to_string)
                    .collect();
                held.sort_unstable();
                if !written || held == wanted {
                    break;
                }
            }
            assert_eq!(held, wanted, "{threads} threads, after {before}");
        }
        // An answer here shows that no search thread brought the session down.
        engine.sync();
        engine.quit();
    }
}

/// `between` is the line sent before the third search.
fn three_searches(between: &str) -> Vec<u64> {
    let go = format!("go depth {UCI_DEPTH}");
    let mut engine = support::Engine::spawn();
    engine.sync();
    let mut counts = Vec::new();
    for round in 0..3 {
        if round == 2 {
            engine.send(between);
        }
        engine.send("position startpos");
        engine.send(&go);
        let lines = engine.read_until("bestmove ");
        let info = lines
            .iter()
            .rfind(|l| l.starts_with(&format!("info depth {UCI_DEPTH} ")))
            .unwrap_or_else(|| panic!("no completed iteration in {lines:?}"));
        let toks: Vec<&str> = info.split_whitespace().collect();
        let at = toks.iter().position(|t| *t == "nodes").expect("nodes");
        counts.push(toks[at + 1].parse().expect("a node count"));
    }
    engine.quit();
    counts
}

/// `Clear Hash` empties the transposition table, and the histories must go with it.
#[test]
fn clear_hash_empties_the_histories() {
    let counts = three_searches("setoption name Clear Hash");
    assert_eq!(
        counts[2], counts[0],
        "the search after Clear Hash did not start as a fresh engine: {counts:?}"
    );
}
