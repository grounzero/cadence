// SPDX-License-Identifier: GPL-3.0-or-later

//! The histories that order a search's moves are kept from one `go` to the next in the same game.
//! The tests show this by the node count, which then differs from that of the same search on a
//! fresh engine.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_engine::search::{Learned, Limits};

const DEPTH: u32 = 7;
const SECOND_DEPTH_IN_ONE_GAME: u32 = 12;

/// This position has many moves of every kind, so every history table is well filled in before
/// depth 7.
const FIRST: &str = "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1";

/// `FIRST` can never lead here, because its pawns have already left d2, e2, b7, e7, g7 and h7 and a
/// pawn cannot go back. So nothing that its search stored in the transposition table is found here,
/// and only the histories can carry over.
const SECOND: &str = "r1b2rk1/1p2p1pp/p1n2n2/8/8/2N2N2/P2PP1PP/R1B2RK1 w - - 0 1";

const AFTER_FIRST: [(&str, u32); 2] = [(FIRST, DEPTH), (SECOND, SECOND_DEPTH_IN_ONE_GAME)];
const FRESH: [(&str, u32); 1] = [(SECOND, SECOND_DEPTH_IN_ONE_GAME)];

/// Searches as a UCI session does, with a new `Search` for each `go` and one set of histories lent
/// to them all, but with a new transposition table each time. A session never empties its table
/// without emptying the histories too, so only here do the searches share nothing else.
fn nodes_in_process(fens: &[&str]) -> Vec<u64> {
    let stop = AtomicBool::new(false);
    let mut learned = Learned::new();
    let mut counts = Vec::new();
    for fen in fens {
        let tt = support::table();
        let mut search = support::search(Limits::depth(DEPTH), &stop, &tt);
        search.swap_learned(&mut learned);
        search.run(&mut support::position(fen), &mut Vec::new());
        search.swap_learned(&mut learned);
        assert_eq!(search.completed_depth(), DEPTH, "{fen}: depth not reached");
        counts.push(search.nodes());
    }
    counts
}

/// `between` is a line sent to the engine before every search but the first.
fn nodes_in_one_game(searches: &[(&str, u32)], between: Option<&str>) -> Vec<Vec<u64>> {
    let mut engine = support::Engine::spawn();
    engine.sync();
    let mut counts = Vec::new();
    for (i, (fen, depth)) in searches.iter().enumerate() {
        if let Some(line) = between.filter(|_| i > 0) {
            engine.send(line);
        }
        engine.send(&format!("position fen {fen}"));
        engine.send(&format!("go depth {depth}"));
        let lines = engine.read_until("bestmove ");
        let by_iteration = (1..=*depth).map(|iteration| {
            let info = lines
                .iter()
                .rfind(|l| l.starts_with(&format!("info depth {iteration} ")))
                .unwrap_or_else(|| panic!("{fen}: no iteration {iteration} in {lines:?}"));
            let toks: Vec<&str> = info.split_whitespace().collect();
            let at = toks.iter().position(|t| *t == "nodes").expect("nodes");
            toks[at + 1].parse::<u64>().expect("a node count")
        });
        counts.push(by_iteration.collect());
    }
    engine.quit();
    counts
}

#[test]
fn a_later_search_in_a_game_starts_from_what_earlier_ones_learned() {
    let after = nodes_in_process(&[FIRST, SECOND])[1];
    let fresh = nodes_in_process(&[SECOND])[0];
    assert_ne!(
        after, fresh,
        "the search after another spent what a fresh one does, so nothing carried over"
    );
}

/// The engine keeps its transposition table between searches too, but nothing in it matches
/// `SECOND`, so only the histories can make the difference.
#[test]
fn the_session_keeps_the_histories_from_one_go_to_the_next() {
    let after = &nodes_in_one_game(&AFTER_FIRST, None)[1];
    let fresh = &nodes_in_one_game(&FRESH, None)[0];
    assert_ne!(
        after, fresh,
        "the search after another spent what a fresh engine does, so nothing carried over"
    );
}

/// The test above shows that the histories change this count, so an equal count here shows that
/// `ucinewgame` emptied them.
#[test]
fn ucinewgame_empties_the_histories_of_the_game_before() {
    let after = &nodes_in_one_game(&AFTER_FIRST, Some("ucinewgame"))[1];
    let fresh = &nodes_in_one_game(&FRESH, None)[0];
    assert_eq!(
        after, fresh,
        "the search after ucinewgame did not spend what a fresh engine does"
    );
}
