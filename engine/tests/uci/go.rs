// SPDX-License-Identifier: GPL-3.0-or-later

//! go, stop and bestmove.

use std::fmt::Write as _;

use cadence_core::position::Board;
use cadence_core::{START_FEN, generate_legal, parse_uci};

use super::assert_bestmove_legal;
use crate::support::{self, Engine, bestmove, bestmoves, talk};

#[test]
fn go_depth_yields_a_legal_bestmove() {
    let out = talk("position startpos\ngo depth 1\nquit\n");
    assert_bestmove_legal(&out, START_FEN, false);
}

#[test]
fn multicore_go_yields_one_legal_bestmove() {
    let (_, lines) = Engine::go_within(
        &["setoption name Threads value 4", "position startpos"],
        "go depth 3",
        std::time::Duration::from_secs(20),
    );
    let out = lines.join("\n");
    assert_bestmove_legal(&out, START_FEN, false);
    assert_eq!(bestmoves(&out).len(), 1, "exactly one bestmove: {out:?}");
    assert!(
        out.lines().any(|line| line.starts_with("info depth 3 ")),
        "the finite search completed rather than being stopped early: {out:?}"
    );
}

/// Each search thread reports what its own search holds as it starts, in a test build: every helper
/// holds the primary's limits and the tunable set over UCI.
#[test]
fn every_search_thread_is_given_the_primary_s_limits_and_tunables() {
    let (_, lines) = Engine::go_within(
        &[
            "setoption name Threads value 4",
            "setoption name reverse_futility_margin value 299",
            "position startpos",
        ],
        "go depth 3",
        std::time::Duration::from_secs(20),
    );
    let given: Vec<(&str, &str)> = lines
        .iter()
        .filter_map(|l| l.strip_prefix("info string search thread "))
        .map(|l| {
            l.split_once(" given ")
                .expect("a thread and what it was given")
        })
        .collect();
    let mut threads: Vec<&str> = given.iter().map(|(t, _)| *t).collect();
    threads.sort_unstable();
    assert_eq!(threads, ["0", "1", "2", "3"], "{lines:?}");
    let primary = given.iter().find(|(t, _)| *t == "0").unwrap().1;
    assert!(
        primary.contains("depth: Some(3)") && primary.contains("299"),
        "the primary's report does not show the go or the option: {primary}"
    );
    for (thread, held) in &given {
        assert_eq!(*held, primary, "thread {thread} was given other settings");
    }
}

/// The one-thread path sets its search up as a group's primary is set up: the same options,
/// position and `go` give thread 0 the same report with one thread and with four.
#[test]
fn one_thread_s_search_is_given_what_a_group_s_primary_is() {
    let given = |threads: &str| {
        let (_, lines) = Engine::go_within(
            &[
                threads,
                "setoption name reverse_futility_margin value 299",
                "position startpos moves e2e4",
            ],
            "go depth 3 searchmoves e7e5 g8f6",
            std::time::Duration::from_secs(20),
        );
        let found: Vec<String> = lines
            .iter()
            .filter_map(|l| l.strip_prefix("info string search thread 0 given "))
            .map(str::to_string)
            .collect();
        assert_eq!(found.len(), 1, "{lines:?}");
        found[0].clone()
    };
    let one = given("setoption name Threads value 1");
    assert!(
        one.contains("depth: Some(3)") && one.contains("299") && !one.contains("filter []"),
        "the report does not show the go, the option and the moves named: {one}"
    );
    assert_eq!(one, given("setoption name Threads value 4"));
}

#[test]
fn multicore_infinite_search_stops_cleanly() {
    let out = talk(
        "setoption name Threads value 4\nposition startpos\ngo infinite\nisready\nstop\nquit\n",
    );
    assert_bestmove_legal(&out, START_FEN, false);
    assert_eq!(bestmoves(&out).len(), 1, "exactly one bestmove: {out:?}");
    assert!(out.lines().any(|line| line == "readyok"), "{out:?}");
}

/// Strictly greater, not a ratio: a group that contributed nothing reports exactly the
/// single-thread count. The summation is asserted deterministically in `search.rs`; this half
/// depends on the helpers being scheduled.
#[test]
fn four_threads_out_node_one_at_a_fixed_depth() {
    // The first depth whose single-thread tree passes the floor, so a search that prunes more
    // cannot shrink the tree under the helpers; depth eight had fallen to about 30,000 nodes.
    let (depth, one) = (8..=20)
        .map(|depth| (depth, nodes_at_fixed_depth(1, depth)))
        .find(|&(_, nodes)| nodes >= THREAD_TREE_NODES)
        .unwrap_or_else(|| panic!("no depth up to 20 reached {THREAD_TREE_NODES} nodes"));
    let four = nodes_at_fixed_depth(4, depth);
    assert!(
        four > one,
        "four threads reported {four} nodes at depth {depth} against one thread's {one}; \
         equal means the group contributed nothing, which is a single-threaded host"
    );
}

/// About the tree Kiwipete's depth eight searched when four threads read 3.7 times one; the start
/// position's tree was too small to separate them on a three-core runner.
const THREAD_TREE_NODES: u64 = 200_000;

/// Kiwipete, whose tree at the depth the floor picks leaves the helpers room to contribute.
const THREAD_POSITION: &str =
    "position fen r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1";

/// Without the singular question, whose cuts from the helpers' entries can shrink the group's tree
/// under one thread's. Fixed depth rather than time, because duplicated work scales with the workers.
fn nodes_at_fixed_depth(threads: usize, depth: u32) -> u64 {
    let option = format!("setoption name Threads value {threads}");
    let (_, lines) = Engine::go_within(
        &[
            &option,
            "setoption name singular_depth value 0",
            THREAD_POSITION,
        ],
        &format!("go depth {depth}"),
        std::time::Duration::from_secs(60),
    );
    let prefix = format!("info depth {depth} ");
    let line = lines
        .iter()
        .rfind(|l| l.starts_with(&prefix))
        .unwrap_or_else(|| panic!("no `{prefix}` line at Threads={threads} in {lines:?}"));
    let mut fields = line.split_whitespace();
    while let Some(field) = fields.next() {
        if field == "nodes" {
            return fields
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or_else(|| panic!("unparsable nodes in `{line}`"));
        }
    }
    panic!("no nodes field in `{line}`")
}

#[test]
fn go_without_a_position_searches_the_start_position() {
    let out = talk("go depth 1\nquit\n");
    assert_bestmove_legal(&out, START_FEN, false);
}

#[test]
fn go_with_a_clock_yields_a_legal_bestmove() {
    let fen = "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1";
    let out = talk(&format!(
        "position fen {fen}\ngo wtime 1000 btime 1000 winc 10 binc 10\nquit\n"
    ));
    assert_bestmove_legal(&out, fen, false);
    let out = talk(&format!("position fen {fen}\ngo movetime 50\nquit\n"));
    assert_bestmove_legal(&out, fen, false);
    // Bare `go`: no limit applies; `stop` ends it.
    let out = talk(&format!("position fen {fen}\ngo\nstop\nquit\n"));
    assert_bestmove_legal(&out, fen, false);
}

#[test]
fn go_after_a_moves_list_searches_the_position_reached() {
    // After 1.e4 e5 2.Nf3 Nc6 3.Bb5 a6, it is White to move in the Ruy Lopez.
    let out = talk("position startpos moves e2e4 e7e5 g1f3 b8c6 f1b5 a7a6\ngo depth 1\nquit\n");
    assert_bestmove_legal(
        &out,
        "r1bqkbnr/1ppp1ppp/p1n5/1B2p3/4P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 0 4",
        false,
    );
}

/// `isready` is answered without ending the search.
#[test]
fn go_infinite_then_stop_yields_a_bestmove_and_isready_is_answered_meanwhile() {
    let out = talk("position startpos\ngo infinite\nisready\nstop\nquit\n");
    assert_bestmove_legal(&out, START_FEN, false);
    let lines: Vec<&str> = out.lines().collect();
    let readyok = lines.iter().position(|l| *l == "readyok").expect("readyok");
    let best = lines
        .iter()
        .position(|l| l.starts_with("bestmove "))
        .expect("bestmove");
    assert!(
        readyok < best,
        "readyok must come before the bestmove that stop produces: {lines:?}"
    );
    assert_eq!(bestmoves(&out).len(), 1, "exactly one bestmove: {out:?}");
}

#[test]
fn quit_during_an_infinite_search_exits() {
    // The subprocess helper fails the test if the process does not come back.
    let out = talk("position startpos\ngo infinite\nquit\n");
    // Whether a bestmove is printed on quit is not specified; if one is, it
    // is legal.
    if !bestmoves(&out).is_empty() {
        assert_bestmove_legal(&out, START_FEN, false);
    }
}

#[test]
fn a_second_go_stops_the_first() {
    let out = talk("position startpos\ngo infinite\ngo infinite\nstop\nquit\n");
    let moves = bestmoves(&out);
    assert_eq!(moves.len(), 2, "one bestmove per go: {out:?}");
}

#[test]
fn stop_without_a_search_is_harmless() {
    let out = talk("stop\nisready\nstop\nquit\n");
    assert!(out.lines().any(|l| l == "readyok"));
    assert_eq!(bestmoves(&out), [] as [String; 0]);
}

#[test]
fn ucinewgame_is_accepted_and_the_next_go_works() {
    let out = talk("ucinewgame\nisready\nposition startpos\ngo depth 1\nquit\n");
    assert!(out.lines().any(|l| l == "readyok"));
    assert_bestmove_legal(&out, START_FEN, false);
}

/// Each `bestmove` in `out`, in order, is legal in the position its `go` searched. So a `go` that
/// answered twice, or not at all, fails the count.
fn assert_each_legal(out: &str, fens: &[&str]) {
    let moves = bestmoves(out);
    assert_eq!(moves.len(), fens.len(), "one bestmove per go: {out:?}");
    for (i, (mv, fen)) in moves.iter().zip(fens).enumerate() {
        let board = Board::from_fen(fen).expect("fen parses");
        assert!(
            parse_uci(&generate_legal(&board), mv).is_some(),
            "bestmove {i}, {mv}, is not legal in {fen}: {out:?}"
        );
    }
}

/// `ucinewgame` stops a running search before it empties the table, so that search answers once,
/// before `readyok`. At four threads the stop joins every helper first.
#[test]
fn ucinewgame_during_a_search_answers_it_once_and_the_next_go_is_legal() {
    let kiwipete = support::standard_fen("kiwipete");
    for threads in [1, 4] {
        let out = talk(&format!(
            "setoption name Threads value {threads}\nposition startpos\ngo infinite\nucinewgame\n\
             isready\nposition fen {kiwipete}\ngo depth 2\nquit\n"
        ));
        let lines: Vec<&str> = out.lines().collect();
        let first = lines
            .iter()
            .position(|l| l.starts_with("bestmove "))
            .unwrap_or_else(|| panic!("Threads {threads}: no bestmove in {out:?}"));
        let ready = lines
            .iter()
            .position(|l| *l == "readyok")
            .unwrap_or_else(|| panic!("Threads {threads}: no readyok in {out:?}"));
        assert!(
            first < ready,
            "Threads {threads}: readyok before the stopped search answered: {out:?}"
        );
        assert_each_legal(&out, &[START_FEN, &kiwipete]);
    }
}

/// `position` stops a running search before it replaces the board, as `go` and `ucinewgame` do, so
/// the old search answers before `readyok` and no answer for it follows the new position.
#[test]
fn position_during_a_search_answers_it_before_the_board_changes() {
    let kiwipete = support::standard_fen("kiwipete");
    for threads in [1, 4] {
        let out = talk(&format!(
            "setoption name Threads value {threads}\nposition startpos\ngo infinite\n\
             position fen {kiwipete}\nisready\nstop\nisready\nquit\n"
        ));
        let lines: Vec<&str> = out.lines().collect();
        let first = lines
            .iter()
            .position(|l| l.starts_with("bestmove "))
            .unwrap_or_else(|| panic!("Threads {threads}: no bestmove in {out:?}"));
        let ready = lines
            .iter()
            .position(|l| *l == "readyok")
            .unwrap_or_else(|| panic!("Threads {threads}: no readyok in {out:?}"));
        assert!(
            first < ready,
            "Threads {threads}: the old search answered after the new position: {out:?}"
        );
        assert_each_legal(&out, &[START_FEN]);
    }
}

/// Sent all at once, so many a `stop` arrives before its search has started. Each `go` still
/// answers exactly once, for the position it was given.
#[test]
fn a_burst_of_go_and_stop_answers_every_go_once() {
    let fens = [
        START_FEN.to_string(),
        support::standard_fen("kiwipete"),
        support::standard_fen("pos3"),
    ];
    for threads in [1, 4] {
        let mut input = format!("setoption name Threads value {threads}\n");
        let mut asked = Vec::new();
        for i in 0..24 {
            let fen = &fens[i % fens.len()];
            let go = if i % 3 == 0 {
                "go depth 3"
            } else {
                "go infinite"
            };
            writeln!(input, "position fen {fen}\n{go}\nstop").expect("a String takes any write");
            asked.push(fen.as_str());
        }
        input.push_str("isready\nquit\n");
        let out = talk(&input);
        assert!(
            out.lines().any(|l| l == "readyok"),
            "Threads {threads}: isready went unanswered: {out:?}"
        );
        assert_each_legal(&out, &asked);
    }
}

/// The opponent did not play the move pondered on: the ponder answers `stop`, and the next search
/// answers for the position actually reached.
#[test]
fn a_ponder_miss_answers_the_stop_and_then_the_position_reached() {
    const PONDERED: &str = "rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2";
    const REACHED: &str = "rnbqkbnr/ppp1pppp/8/3p4/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2";
    let out = talk(
        "position startpos moves e2e4 e7e5\ngo ponder wtime 60000 btime 60000\nstop\n\
         position startpos moves e2e4 d7d5\ngo depth 2\nquit\n",
    );
    assert_each_legal(&out, &[PONDERED, REACHED]);
}

/// A new table is allocated only once the running search has stopped, so its `bestmove` comes
/// before the `readyok` that follows, with no `stop` sent and never two tables resident.
#[test]
fn setting_hash_during_a_search_stops_it_first() {
    const SEARCHED: &str = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1";
    let during = Engine::within(std::time::Duration::from_secs(60), || {
        let mut e = Engine::spawn();
        e.send(&format!("position fen {SEARCHED}"));
        e.sync();
        e.send("go infinite");
        e.send("setoption name Hash value 2");
        let during = e.sync().join("\n");
        e.quit();
        during
    });
    assert_eq!(bestmoves(&during).len(), 1, "{during:?}");
    assert_bestmove_legal(&during, SEARCHED, false);
}

/// The running search holds its own tablebases, so a path set while it runs waits for the next
/// search: both answers are legal where the search started.
#[test]
fn a_tablebase_path_set_during_a_search_waits_for_the_next_one() {
    const SEARCHED: &str = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1";
    let tables = std::env::temp_dir().display().to_string();
    let sent = format!("setoption name SyzygyPath value {tables}");
    let (during, after) = Engine::within(std::time::Duration::from_secs(60), move || {
        let mut e = Engine::spawn();
        e.send(&format!("position fen {SEARCHED}"));
        e.sync();
        e.send("go infinite");
        e.send(&sent);
        let mut during = e.sync();
        e.send("stop");
        during.extend(e.read_until("bestmove "));
        e.send("go depth 2");
        let after = e.read_until("bestmove ");
        e.quit();
        (during.join("\n"), after.join("\n"))
    });
    assert_eq!(bestmoves(&during).len(), 1, "{during:?}");
    assert_bestmove_legal(&during, SEARCHED, false);
    assert_bestmove_legal(&after, SEARCHED, false);
}

#[test]
fn bestmove_on_a_position_with_no_legal_move_is_the_null_move() {
    for fen in [
        "7k/5Q2/6K1/8/8/8/8/8 b - - 0 1", // mated
        "7k/8/6Q1/8/8/8/8/7K b - - 0 1",  // stalemated
    ] {
        let out = talk(&format!("position fen {fen}\ngo depth 1\nquit\n"));
        assert_eq!(bestmove(&out), "0000", "{fen}: {out:?}");
    }
}

/// A root with no move to search still says how it stands before `bestmove 0000`, so a GUI that
/// reads the score from the last `info` line reads this one.
#[test]
fn a_root_with_no_legal_move_reports_its_score() {
    for (fen, score) in [
        ("7k/6Q1/6K1/8/8/8/8/8 b - - 0 1", "mate 0"),
        ("7k/8/6Q1/8/8/8/8/7K b - - 0 1", "cp 0"),
    ] {
        let out = talk(&format!("position fen {fen}\ngo depth 1\nquit\n"));
        let line = format!("info depth 0 score {score}");
        assert!(
            out.lines().any(|l| l == line),
            "{fen}: no `{line}` in {out:?}"
        );
    }
}

/// The path is the value as the GUI sent it, so one holding a run of spaces names its own
/// directory and not another.
#[test]
fn a_syzygy_path_keeps_its_own_spacing() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("syzygy  two spaces");
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let path = dir.to_str().expect("a path");
    let input = format!("setoption name SyzygyPath value {path}\nisready\nquit\n");
    let out = talk(&input);
    let said: Vec<&str> = out
        .lines()
        .filter(|l| l.starts_with("info string SyzygyPath"))
        .collect();
    assert!(
        said.iter().all(|l| !l.contains("two spaces")),
        "{path:?}: {said:?}"
    );
    assert!(
        said.iter().any(|l| l.contains(" 0 table files")),
        "{path:?}: {said:?}"
    );
}

/// A castle is what exercises the branch, so at least one castling bestmove is required. It sits at
/// its threshold, four of four, and the search is deterministic, so a failure on every machine is a
/// king-table change and one on some runners a race.
#[test]
fn castling_bestmove_is_spelled_per_the_option() {
    let fens = [
        "1k6/8/8/8/8/8/8/2K4R w H - 0 1",
        "1k6/8/8/8/8/8/8/RK6 w A - 0 1",
        "4k3/8/8/8/8/8/8/R3K3 w Q - 0 1",
        "4k3/8/8/8/8/8/8/4K2R w K - 0 1",
        "r3k3/8/8/8/8/8/8/4K3 b q - 0 1",
        "4k2r/8/8/8/8/8/8/4K3 b k - 0 1",
        "4k3/8/8/8/8/8/8/R3K2R w KQ - 0 1",
        "r3k2r/8/8/8/8/8/8/4K3 b kq - 0 1",
        // With enough material that castling is what the search chooses, standard and DFRC, both
        // colours.
        "r2qk2r/pppppppp/2n2n2/8/8/2N2N2/PPPPPPPP/R2QK2R w Kk - 0 1",
        "r2qk2r/pppppppp/2n2n2/8/8/2N2N2/PPPPPPPP/R2QK2R b Kk - 0 1",
        "nnrkqbbr/pppppppp/8/8/8/8/PPPPPPPP/NNRKQBBR w HChc - 0 1",
        "nnrkqbbr/pppppppp/8/8/8/8/PPPPPPPP/NNRKQBBR b HChc - 0 1",
    ];
    let mut castles = 0;
    for chess960 in [false, true] {
        for fen in fens {
            let value = if chess960 { "true" } else { "false" };
            // Read to the bestmove before quitting: `quit` stops a running search, so the move
            // would turn on whether depth one had finished.
            let option = format!("setoption name UCI_Chess960 value {value}");
            let position = format!("position fen {fen}");
            // The handcrafted king table is what makes these castles the choice at depth one.
            let (_, lines) = Engine::go_within(
                &[
                    "setoption name Use NNUE value false",
                    option.as_str(),
                    position.as_str(),
                ],
                "go depth 1",
                support::SUBPROCESS_TIMEOUT,
            );
            let out = lines.join("\n");
            assert_bestmove_legal(&out, fen, chess960);
            let board = Board::from_fen(fen).expect("fen parses");
            let legal = generate_legal(&board);
            let m = parse_uci(&legal, &bestmove(&out)).expect("checked legal above");
            if m.is_castle() {
                castles += 1;
            }
        }
    }
    assert!(
        castles >= 4,
        "only {castles} castling bestmoves, so the spelling branch went under-tested"
    );
}

/// A `searchmoves` list none of whose moves is legal names nothing to search, so the answer is the
/// null move rather than a search of every move.
#[test]
fn searchmoves_with_no_legal_move_answers_the_null_move() {
    for go in [
        "go depth 3 searchmoves e7e5 a1a8",
        "go searchmoves e2e5 depth 3",
    ] {
        let lines = Engine::go(&["position startpos"], go);
        assert_eq!(
            lines.last().map(String::as_str),
            Some("bestmove 0000"),
            "{go}: {lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("info string") && l.contains("searchmoves")),
            "{go}: {lines:?}"
        );
    }
}

/// Ruled: a `position` command that fails is remembered, and every `go` until a valid one answers
/// `bestmove 0000`, saying why in an info string and searching nothing.
#[test]
fn go_after_a_failed_position_searches_nothing_until_a_valid_one() {
    const FAILED: &str = "info string go: the last position command failed";
    for failed in [
        "position startpos moves e2e4 e7e5 e2e4",
        "position startpos moves e2e5",
        "position fen garbage moves g1f3",
        "position fen 8/8/8/8/8/8/8/8 w - - 0 1",
        "position somethingelse",
    ] {
        let mut e = Engine::spawn();
        e.send("position startpos moves e2e4 e7e5");
        e.send(failed);
        for _ in 0..2 {
            e.send("go depth 1");
            let lines = e.read_until("bestmove ");
            let said = lines.iter().any(|l| l.starts_with(FAILED));
            assert!(said, "{failed}: {lines:?}");
            assert_eq!(lines.last().map(String::as_str), Some("bestmove 0000"));
        }
        e.send("position startpos moves e2e4");
        e.send("go depth 1");
        let out = e.read_until("bestmove ").join("\n");
        assert_bestmove_legal(
            &out,
            "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1",
            false,
        );
        assert!(!out.contains(FAILED), "{failed}: {out:?}");
        e.quit();
    }
}

/// The side not to move in check once made generation offer the king capture and abort the process
/// mid-search. `Engine::go_within`, because `talk`'s piped `quit` stops the search before the
/// fault, and the deadline because the unfixed engine hangs rather than fails in the test profile.
#[test]
fn go_on_a_position_with_the_side_not_to_move_in_check_returns_a_move() {
    for fen in [
        "k7/8/8/8/8/8/8/R6K w - - 0 1",
        "4k3/8/8/8/8/8/8/4R2K w - - 0 1",
        // Adjacent kings: the same abort reached through the checkers rather
        // than through the target sets.
        "kK6/8/8/8/8/8/8/8 w - - 0 1",
    ] {
        let (_, lines) = Engine::go_within(
            &[&format!("position fen {fen}")],
            "go depth 4",
            std::time::Duration::from_secs(20),
        );
        assert_bestmove_legal(&lines.join("\n"), fen, false);
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("info string position:") && l.contains("not to move")),
            "{fen}: the position is not named as illegal: {lines:?}"
        );
    }
}
