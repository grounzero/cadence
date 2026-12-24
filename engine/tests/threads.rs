// SPDX-License-Identifier: GPL-3.0-or-later

//! Searches with helper threads and with pondering, run through the binary because the UCI session
//! is what starts, tells and stops the threads.

mod support;

use std::time::{Duration, Instant};

use cadence_core::position::Board;
use cadence_core::{START_FEN, generate_legal, parse_uci};
use support::Engine;

const POSITIONS: [&str; 4] = [
    START_FEN,
    "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
    "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
    "r4rk1/1pp1qppp/p1np1n2/2b1p1B1/2B1P1b1/P1NP1N2/1PP1QPPP/R4RK1 w - - 0 10",
];

fn node_counts(lines: &[String]) -> Vec<u64> {
    lines
        .iter()
        .filter(|l| l.starts_with("info "))
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            words.find(|&w| w == "nodes")?;
            words.next()?.parse().ok()
        })
        .collect()
}

fn assert_one_legal_answer(fen: &str, lines: &[String], label: &str) {
    let answers: Vec<&String> = lines
        .iter()
        .filter(|l| l.starts_with("bestmove "))
        .collect();
    assert_eq!(answers.len(), 1, "{label}: {lines:?}");
    let mv = answers[0].split_whitespace().nth(1).expect("a move");
    let board = Board::from_fen(fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
    assert!(
        parse_uci(&generate_legal(&board), mv).is_some(),
        "{label}: {mv} is not legal in {fen}"
    );
}

#[test]
fn a_parallel_search_answers_once_with_a_legal_move_and_counts_upward() {
    for threads in [2, 4] {
        for fen in POSITIONS {
            let lines = Engine::within(Duration::from_secs(120), move || {
                let mut e = Engine::spawn();
                e.send(&format!("setoption name Threads value {threads}"));
                e.send(&format!("position fen {fen}"));
                e.sync();
                e.send("go depth 6");
                let mut lines = e.read_until("bestmove ");
                // A second `bestmove` would be printed before this `readyok`.
                lines.extend(e.sync());
                e.quit();
                lines
            });
            let label = format!("Threads {threads}, {fen}");
            assert_one_legal_answer(fen, &lines, &label);
            let nodes = node_counts(&lines);
            assert!(!nodes.is_empty(), "{label}: no info line");
            assert!(nodes.windows(2).all(|w| w[0] <= w[1]), "{label}: {nodes:?}");
        }
    }
}

/// Depth 9 is past the depth where the singular question is first asked, so the threads also share
/// the table entries that raise it.
#[test]
fn four_threads_with_the_singular_question_answer_once_with_a_legal_move() {
    for fen in [POSITIONS[0], POSITIONS[3]] {
        let lines = Engine::within(Duration::from_secs(240), move || {
            let mut e = Engine::spawn();
            e.send("setoption name Threads value 4");
            e.send(&format!("position fen {fen}"));
            e.sync();
            e.send("go depth 9");
            let mut lines = e.read_until("bestmove ");
            lines.extend(e.sync());
            e.quit();
            lines
        });
        let label = format!("Threads 4 at depth 9, {fen}");
        assert_one_legal_answer(fen, &lines, &label);
        assert!(
            lines.iter().any(|l| l.starts_with("info depth 9 ")),
            "{label}: depth 9 not reached in {lines:?}"
        );
        let nodes = node_counts(&lines);
        assert!(nodes.windows(2).all(|w| w[0] <= w[1]), "{label}: {nodes:?}");
    }
}

/// Each thread publishes its node count every 64 nodes and reads the others', so the group stops
/// only a little past the limit.
#[test]
fn a_node_limit_holds_across_threads() {
    const LIMIT: u64 = 20_000;
    let fen = POSITIONS[1];
    let lines = Engine::within(Duration::from_secs(60), move || {
        let mut e = Engine::spawn();
        e.send("setoption name Threads value 3");
        e.send(&format!("position fen {fen}"));
        e.sync();
        e.send(&format!("go nodes {LIMIT}"));
        let lines = e.read_until("bestmove ");
        e.quit();
        lines
    });
    assert_one_legal_answer(fen, &lines, "go nodes");
    let nodes = node_counts(&lines);
    assert!(!nodes.is_empty(), "no info line: {lines:?}");
    for n in nodes {
        assert!(
            n <= LIMIT + 3 * 1024,
            "{n} nodes against {LIMIT}: {lines:?}"
        );
    }
}

/// Helpers can spend the group's whole count before the first thread has a line. A limit of one
/// node shows whether the answer still comes from a searched line.
#[test]
fn a_node_limit_with_helpers_answers_from_a_searched_line() {
    for fen in POSITIONS {
        let lines = Engine::within(Duration::from_secs(60), move || {
            let mut e = Engine::spawn();
            e.send("setoption name Threads value 3");
            e.send(&format!("position fen {fen}"));
            e.sync();
            e.send("go nodes 1");
            let lines = e.read_until("bestmove ");
            e.quit();
            lines
        });
        assert_one_legal_answer(fen, &lines, "go nodes 1");
        let line = lines
            .iter()
            .rfind(|l| l.starts_with("info ") && l.contains(" pv "))
            .unwrap_or_else(|| panic!("{fen}: no searched line: {lines:?}"));
        let first = line
            .split(" pv ")
            .nth(1)
            .and_then(|pv| pv.split_whitespace().next());
        let answer = lines
            .iter()
            .find_map(|l| l.strip_prefix("bestmove "))
            .and_then(|rest| rest.split_whitespace().next());
        assert_eq!(first, answer, "{fen}: {lines:?}");
    }
}

/// After the hit the search may spend its hard budget, about 240 ms on this clock. The rest of the
/// limit is for a loaded test machine.
#[test]
fn a_ponderhit_is_answered_inside_the_budget() {
    for threads in [1, 2, 4] {
        let elapsed = Engine::within(Duration::from_secs(30), move || {
            let mut e = Engine::spawn();
            e.send(&format!("setoption name Threads value {threads}"));
            e.send("position startpos");
            e.sync();
            e.send("go ponder wtime 2000 btime 2000");
            std::thread::sleep(Duration::from_millis(300));
            let start = Instant::now();
            e.send("ponderhit");
            e.read_until("bestmove ");
            let elapsed = start.elapsed();
            e.quit();
            elapsed
        });
        assert!(
            elapsed < Duration::from_millis(1500),
            "Threads {threads}: {elapsed:?} after the hit"
        );
    }
}

#[test]
fn an_open_ended_search_answers_stop_at_once() {
    for go in ["go ponder wtime 60000 btime 60000", "go infinite"] {
        for threads in [1, 3] {
            let (elapsed, lines) = Engine::within(Duration::from_secs(30), move || {
                let mut e = Engine::spawn();
                e.send(&format!("setoption name Threads value {threads}"));
                e.send("position startpos");
                e.sync();
                e.send(go);
                std::thread::sleep(Duration::from_millis(300));
                let start = Instant::now();
                e.send("stop");
                let lines = e.read_until("bestmove ");
                let elapsed = start.elapsed();
                e.quit();
                (elapsed, lines)
            });
            assert!(
                elapsed < Duration::from_millis(1000),
                "`{go}` at Threads {threads}: {elapsed:?}, {lines:?}"
            );
            assert_one_legal_answer(START_FEN, &lines, go);
        }
    }
}
