// SPDX-License-Identifier: GPL-3.0-or-later

//! Reading the table files: known results, the limit on open files, missing and damaged files, and
//! a read the operating system holds up. None of these may crash a session or leave a `go` without
//! an answer.

use std::sync::atomic::AtomicBool;

use cadence_core::{Move, generate_legal, parse_uci};
use cadence_engine::datagen::game::{Switches, research};
use cadence_engine::score::{self, is_decisive, points, tb_win_in};
use cadence_engine::search::{Limits, singular_beta};
use cadence_engine::syzygy::{Tables, Wdl};
use cadence_engine::transposition_table::Bound;
use cadence_engine::tune::{Tunable, Tunables};

use super::{fixture_files, fixture_set, fixtures, loaded, scratch, wdl_only};
use crate::support::{self, Engine, board, table};

/// Each outcome is known from the game and not read from a table, so a table that is read wrongly
/// fails here. The positions are a mate in one, a lost side to move, a capture into a won ending, a
/// pawn about to queen, and three draws.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn named_positions_probe_to_their_known_outcome() {
    let tables = loaded(&fixtures());
    let cases: [(&str, Wdl, Option<i32>); 7] = [
        ("k7/8/1K6/8/8/8/7Q/8 w - - 0 1", Wdl::Win, Some(1)),
        ("k7/8/2K5/8/8/8/7Q/8 b - - 0 1", Wdl::Loss, None),
        ("8/8/8/8/8/8/1b2R3/K5k1 w - - 0 1", Wdl::Win, Some(1)),
        ("8/P7/8/8/8/8/8/K6k w - - 0 1", Wdl::Win, Some(1)),
        ("8/8/8/8/8/8/2B5/K1k5 w - - 0 1", Wdl::Draw, Some(0)),
        ("k7/8/8/8/8/8/P7/K7 w - - 0 1", Wdl::Draw, Some(0)),
        ("4k3/8/8/8/8/8/8/1N2K3 w - - 0 1", Wdl::Draw, Some(0)),
    ];
    for (fen, wdl, dtz) in cases {
        let b = board(fen);
        assert_eq!(tables.probe_wdl(&b), Some(wdl), "{fen}");
        let found = tables
            .probe_dtz(&b)
            .unwrap_or_else(|| panic!("{fen}: no distance"));
        match dtz {
            Some(plies) => assert_eq!(found, plies, "{fen}"),
            None => assert!(found < 0, "{fen}: {found}"),
        }
    }
    assert_eq!(tables.failures(), 0);
}

/// The positions are of ten different endings, so that probing them all opens many table files.
const ACROSS_TABLES: [&str; 10] = [
    "k7/8/1K6/8/8/8/7Q/8 w - - 0 1",
    "8/8/8/4k3/8/8/8/R3K3 w - - 0 1",
    "8/8/8/4k3/8/8/8/1N2K1B1 w - - 0 1",
    "8/8/3k4/8/8/2r5/8/R3K3 w - - 0 1",
    "8/4k3/8/3p4/8/4P3/8/4K3 w - - 0 1",
    "8/8/3k4/8/8/2r5/8/RR2K3 w - - 0 1",
    "8/4k3/8/8/8/3PP3/8/4K3 w - - 0 1",
    "8/8/3k4/5b2/8/8/8/R3K3 w - - 0 1",
    "8/4k3/3p4/8/8/3PP3/8/4K3 b - - 0 1",
    "8/8/3k4/8/8/8/8/2B1K3 w - - 0 1",
];

/// The WDL and DTZ answers, each `None` where the tables gave none.
type Answer = (Option<Wdl>, Option<i32>);

/// Every position is asked twice, so that a file closed in between has to be opened again.
fn probed(tables: &Tables) -> (Vec<Answer>, usize) {
    let mut answers = Vec::new();
    let mut most = 0;
    for _ in 0..2 {
        for fen in ACROSS_TABLES {
            let b = board(fen);
            answers.push((tables.probe_wdl(&b), tables.probe_dtz(&b)));
            most = most.max(tables.open_files());
        }
    }
    (answers, most)
}

/// A set that may keep few files open must close and reopen them, and still answer as one without a
/// limit does. With a limit just large enough it must close none.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_set_at_or_past_its_open_file_limit_answers_as_an_unlimited_one() {
    let set = fixture_set("open-limit");
    let dir = set.display().to_string();
    let unlimited = loaded(&dir);
    let (expected, needed) = probed(&unlimited);
    assert!(needed > 2, "the positions open only {needed} files");
    for limit in [needed, needed - 1, 2] {
        let (tables, problems) = Tables::load_with_open_limit(&dir, 7, limit);
        assert!(problems.is_empty(), "{problems:?}");
        let (answers, most) = probed(&tables);
        assert_eq!(answers, expected, "limit {limit}");
        assert!(most <= limit, "limit {limit}: {most} open");
        if limit == needed {
            assert_eq!(
                tables.open_files(),
                needed,
                "at the limit, nothing is closed"
            );
        }
        assert_eq!(tables.failures(), unlimited.failures(), "limit {limit}");
    }
}

/// Taking the bishop leaves a won rook ending, which the search should read from the table and not
/// search out.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn the_search_probes_after_a_capture_and_scores_the_band() {
    let wdl_only = scratch(
        "probe",
        &["KBvK.rtbw", "KRvK.rtbw", "KRvKB.rtbw", "KQvK.rtbw"],
    );
    let tables = loaded(&wdl_only.display().to_string());
    let fen = "8/8/8/8/8/8/1b2R3/K5k1 w - - 0 1";
    let mut b = board(fen);
    let ranked = tables.rank_root(&mut b, &[]).unwrap();
    assert!(!ranked.decided);
    tables.reset_hits();
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut search = support::search(Limits::depth(5), &stop, &tt);
    search.set_root_filter(&ranked.moves);
    search.set_tables(&tables, ranked.decided);
    search.run(&mut support::position(fen), &mut Vec::new());
    assert!(tables.hits() > 0, "no probe answered");
    let score = search.reported_score();
    assert!(score > points(0) && is_decisive(score), "{score}");
    let _ = std::fs::remove_dir_all(wdl_only);
}

/// A tablebase cutoff must keep the move the transposition table already holds for the node, so
/// that a later visit tries it first. The draw is stored at the node's own depth, and the win at
/// 49, a depth trusted only while the fifty-move counter is zero.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_table_cutoff_keeps_the_move_the_transposition_table_held() {
    let only = fixture_set("tt-move");
    let tables = loaded(&only.display().to_string());
    for (fen, mv, depth) in [
        ("k7/8/8/8/8/8/P7/K7 w - - 0 1", "a1b1", 5),
        ("8/8/8/3k4/8/8/8/R3K3 w - - 0 1", "a1a4", 49),
    ] {
        let b = board(fen);
        let m = parse_uci(&generate_legal(&b), mv).unwrap();
        let tt = table();
        tt.store(b.key(), m, 0, 0, Bound::Upper);
        let stop = AtomicBool::new(false);
        let mut search = support::search(Limits::depth(5), &stop, &tt);
        search.set_tables(&tables, false);
        let _ = search.node_window(&mut support::position(fen), 5, 1, points(99), points(100));
        let hit = tt.probe(b.key()).expect("the node stored its entry");
        assert_eq!((hit.mv, hit.depth), (m, depth), "{fen}");
    }
    let _ = std::fs::remove_dir_all(only);
}

/// This win is 64 plies from zeroing, so it is real at a counter of 0 and drawn at 41. The
/// transposition table does not know the counter, so the win stored first must not be read back for
/// the second.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_table_win_stored_at_a_zero_clock_is_not_read_back_where_the_clock_draws_it() {
    let only = fixture_set("clock");
    let tables = loaded(&only.display().to_string());
    let at = |clock: u32| format!("8/8/8/8/8/8/2k5/KNB5 w - - {clock} 40");
    let dtz = tables.probe_dtz(&board(&at(0))).expect("a distance");
    assert!(41 + dtz > 100, "{dtz} plies to zeroing");
    let stop = AtomicBool::new(false);
    let tt = table();
    let ask = |clock: u32| {
        let mut search = support::search(Limits::depth(5), &stop, &tt);
        search.set_tables(&tables, false);
        search.node_window(
            &mut support::position(&at(clock)),
            5,
            1,
            points(0),
            points(1),
        )
    };
    let won = ask(0);
    assert!(won > points(0) && is_decisive(won), "at clock 0: {won}");
    let read = ask(41);
    assert!(!is_decisive(read), "at clock 41 the table answered {read}");
    let _ = std::fs::remove_dir_all(only);
}

/// Beta is one point above the least the table guarantees the node (its floor). Raising alpha to
/// that floor would leave a node on the principal variation a window one point wide, which a debug
/// build refuses.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_floor_one_under_beta_leaves_the_pv_node_s_window_open() {
    let only = fixture_set("floor");
    let tables = loaded(&only.display().to_string());
    let fen = "8/8/8/4k3/8/8/8/R3K3 w - - 0 1";
    assert_eq!(tables.probe_wdl(&board(fen)), Some(Wdl::Win));
    let floor = tb_win_in(1);
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut search = support::search(Limits::depth(3), &stop, &tt);
    search.set_tables(&tables, false);
    let value = search.node_window(
        &mut support::position(fen),
        3,
        1,
        points(0),
        score::above(floor),
    );
    assert!(value >= floor, "{value} under the floor {floor}");
    let _ = std::fs::remove_dir_all(only);
}

/// The tablebases say that Black is lost, but the window reaches below every such score, so they do
/// not end the node. The other king move reaches the singular beta, and returning that score would
/// contradict them.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn multicut_returns_nothing_past_a_table_loss() {
    let only = fixture_set("multicut-ceiling");
    let tables = loaded(&only.display().to_string());
    let fen = "8/8/8/8/8/8/1K2R3/6k1 b - - 0 1";
    assert_eq!(tables.probe_wdl(&board(fen)), Some(Wdl::Loss));
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut node = support::netted(fen);
    let held = parse_uci(&generate_legal(&node), "g1f1").expect("a legal king move");
    tt.store(node.key(), held, -5_000, 7, Bound::Lower);
    let margin = Tunables::DEFAULT.get(Tunable::SingularMargin);
    let s_beta = singular_beta(points(-5_000), 8, margin);
    let mut search = support::search(Limits::depth(8), &stop, &tt);
    search.set_tables(&tables, false);
    let value = search.node_window(&mut node, 8, 1, -score::INFINITE, s_beta);
    assert_eq!(search.singular_tests(), 1, "the question was not asked");
    assert!(
        value <= score::tb_loss_in(1),
        "{value} above the table's loss"
    );
    let _ = std::fs::remove_dir_all(only);
}

#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_score_equal_to_the_table_win_is_stored_as_exact() {
    let only = fixture_set("floor-exact");
    let tables = loaded(&only.display().to_string());
    let fen = "8/8/8/4k3/8/8/8/R3K3 w - - 0 1";
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut search = support::search(Limits::depth(1), &stop, &tt);
    search.set_tables(&tables, false);
    let (alpha, beta) = (-score::INFINITE, score::INFINITE);
    let value = search.node_window(&mut support::position(fen), 1, 1, alpha, beta);
    assert_eq!(value, tb_win_in(1));
    let hit = tt.probe(board(fen).key()).expect("the node was stored");
    assert_eq!((hit.bound, hit.depth), (Bound::Exact, 1));
    let _ = std::fs::remove_dir_all(only);
}

#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_score_past_a_table_limit_is_stored_as_that_limit() {
    let only = fixture_set("past-limit");
    let tables = loaded(&only.display().to_string());
    let (won, lost) = (tb_win_in(1), score::tb_loss_in(1));
    let past_the_win = (points(0), score::above(won));
    let unlimited = (-score::INFINITE, score::INFINITE);
    let cases = [
        (
            "8/8/8/4k3/8/8/8/R3K3 w - - 0 1",
            past_the_win,
            won,
            Bound::Lower,
        ),
        (
            "8/8/8/8/8/8/1K2R3/6k1 b - - 0 1",
            unlimited,
            lost,
            Bound::Upper,
        ),
    ];
    for (fen, (alpha, beta), limit, bound) in cases {
        let stop = AtomicBool::new(false);
        let tt = table();
        let mut search = support::search(Limits::depth(1), &stop, &tt);
        search.set_tables(&tables, false);
        let value = search.node_window(&mut support::position(fen), 1, 1, alpha, beta);
        assert_eq!(value, limit, "{fen}");
        let hit = tt.probe(board(fen).key()).expect("the node was stored");
        assert_eq!(hit.score.read(1), Some(limit), "{fen}");
        assert_eq!((hit.bound, hit.depth), (bound, 49), "{fen}");
    }
    let _ = std::fs::remove_dir_all(only);
}

#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_stored_score_answers_before_the_tablebases_are_asked() {
    let only = fixture_set("stored-first");
    let tables = loaded(&only.display().to_string());
    let fen = "8/8/8/4k3/8/8/8/R3K3 w - - 0 1";
    let stop = AtomicBool::new(false);
    let tt = table();
    tt.store(board(fen).key(), Move::NULL, 100, 1, Bound::Exact);
    let mut search = support::search(Limits::depth(1), &stop, &tt);
    search.set_tables(&tables, false);
    let (alpha, beta) = (-score::INFINITE, score::INFINITE);
    let value = search.node_window(&mut support::position(fen), 1, 1, alpha, beta);
    assert_eq!(value, points(100));
    assert_eq!(tables.hits(), 0);
    let _ = std::fs::remove_dir_all(only);
}

#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_stopped_verification_returns_the_marker_past_a_table_limit() {
    let only = fixture_set("stopped-verification");
    let tables = loaded(&only.display().to_string());
    let fen = "8/8/8/4k3/8/8/8/R3K3 w - - 0 1";
    for nodes in [2, 5] {
        let stop = AtomicBool::new(false);
        let tt = table();
        let mut node = support::netted(fen);
        let rook = parse_uci(&generate_legal(&node), "a1a4").expect("a legal rook move");
        tt.store(node.key(), rook, 300, 7, Bound::Lower);
        let limits = Limits {
            nodes: Some(nodes),
            ..Limits::default()
        };
        let mut search = support::search(limits, &stop, &tt);
        search.set_tables(&tables, false);
        let value = search.node_window(&mut node, 8, 1, -score::INFINITE, score::INFINITE);
        assert_eq!(search.singular_tests(), 1, "the question was not asked");
        assert_eq!(value, score::ABORTED, "stopped at {nodes} nodes");
    }
    let _ = std::fs::remove_dir_all(only);
}

#[test]
#[cfg(debug_assertions)]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_table_loss_leaves_every_move_to_be_searched() {
    let only = fixture_set("ceiling");
    let tables = loaded(&only.display().to_string());
    let fen = "8/8/8/8/8/8/1K2R3/6k1 b - - 0 1";
    let legal = generate_legal(&board(fen));
    assert!(legal.len() > 1, "one move cannot show that all are tried");
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut search = support::search(Limits::depth(1), &stop, &tt);
    search.set_tables(&tables, false);
    search.trace_calls();
    let (alpha, beta) = (-score::INFINITE, score::INFINITE);
    let value = search.node_window(&mut support::position(fen), 1, 1, alpha, beta);
    assert_eq!(value, score::tb_loss_in(1));
    for m in legal.iter() {
        let tried = search.calls().iter().any(|c| c.ply == 2 && c.moved == m);
        assert!(tried, "{} was not searched", m.to_uci_chess960());
    }
    let _ = std::fs::remove_dir_all(only);
}

/// The tablebases say that White wins, but the window reaches above every such score, so they do
/// not end the node. The verification must search the other moves and not take that answer.
#[test]
#[cfg(debug_assertions)]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn the_excluded_node_takes_no_table_answer() {
    let only = fixture_set("excluded-no-table");
    let tables = loaded(&only.display().to_string());
    let fen = "8/8/8/4k3/8/8/8/R3K3 w - - 0 1";
    assert_eq!(tables.probe_wdl(&board(fen)), Some(Wdl::Win));
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut node = support::netted(fen);
    let rook = parse_uci(&generate_legal(&node), "a1a4").expect("a legal rook move");
    tt.store(node.key(), rook, 300, 7, Bound::Lower);
    let mut search = support::search(Limits::depth(8), &stop, &tt);
    search.set_tables(&tables, false);
    search.trace_calls();
    let _ = search.node_window(&mut node, 8, 1, -score::INFINITE, score::INFINITE);
    assert_eq!(search.singular_tests(), 1, "the question was not asked");
    assert!(
        search
            .calls()
            .iter()
            .any(|c| c.verifying == 1 && c.ply == 2),
        "the verification searched no move"
    );
    let _ = std::fs::remove_dir_all(only);
}

#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn outside_the_tables_there_is_no_result_and_no_panic() {
    let only = fixture_set("cardinality");
    let tables = loaded(&only.display().to_string());
    assert_eq!(tables.cardinality(), 4);
    let mut castling = board("4k3/8/8/8/8/8/8/R3K3 w Q - 0 1");
    assert!(!tables.covers(&castling));
    assert!(tables.rank_root(&mut castling, &[]).is_none());
    let mut crowded = board("4k3/8/8/8/8/8/PP6/R3K3 w - - 0 1");
    assert!(!tables.covers(&crowded));
    assert!(tables.rank_root(&mut crowded, &[]).is_none());
    let missing = board("3rk3/8/8/8/8/8/8/3QK3 w - - 0 1");
    assert!(tables.covers(&missing));
    assert_eq!(tables.probe_wdl(&missing), None);
    assert_eq!(tables.failures(), 1);

    let spoilt = scratch("spoilt", &["KQvK.rtbw", "KQvK.rtbz"]);
    let path = spoilt.join("KQvK.rtbw");
    let mut bytes = std::fs::read(&path).unwrap();
    for b in &mut bytes[..4] {
        *b ^= 0xff;
    }
    std::fs::write(&path, bytes).unwrap();
    let tables = loaded(&spoilt.display().to_string());
    assert_eq!(
        tables.probe_wdl(&board("k7/8/1K6/8/8/8/7Q/8 w - - 0 1")),
        None
    );
    assert_eq!(tables.failures(), 1);
    let _ = std::fs::remove_dir_all(spoilt);
    let _ = std::fs::remove_dir_all(only);
}

/// `proven` answers only where the tables are certain of the side to move's result under its
/// fifty-move counter. Outside the tables, and where a distance is needed and missing, it gives
/// nothing.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_proven_result_is_the_side_to_move_s_own_under_its_counter() {
    let only = fixture_set("proven");
    let tables = loaded(&only.display().to_string());
    let proven = |fen: &str| tables.proven(&board(fen));
    assert_eq!(proven("k7/8/1K6/8/8/8/7Q/8 w - - 0 1"), Some(Wdl::Win));
    assert_eq!(proven("k7/8/2K5/8/8/8/7Q/8 b - - 0 1"), Some(Wdl::Loss));
    assert_eq!(proven("8/8/8/8/8/8/2B5/K1k5 w - - 57 80"), Some(Wdl::Draw));
    let at = |clock: i32| format!("8/8/8/8/8/8/2k5/KNB5 w - - {clock} 40");
    let dtz = tables.probe_dtz(&board(&at(0))).expect("a distance");
    assert_eq!(proven(&at(0)), Some(Wdl::Win));
    // A rounded distance may be one ply longer than it reads, so each counter is set one ply away
    // from 100.
    assert_eq!(proven(&at(99 - dtz)), Some(Wdl::Win), "{dtz} plies");
    assert_eq!(proven(&at(101 - dtz)), Some(Wdl::Draw), "{dtz} plies");
    assert_eq!(proven("4k3/8/8/8/8/8/8/R3K3 w Q - 0 1"), None);
    assert_eq!(proven("4k3/8/8/8/8/8/PP6/R3K3 w - - 0 1"), None);
    assert_eq!(proven("3rk3/8/8/8/8/8/8/3QK3 w - - 0 1"), None);
    assert_eq!(tables.failures(), 1);

    let wdl = wdl_only("proven-wdl");
    let tables = loaded(&wdl.display().to_string());
    let proven = |fen: &str| tables.proven(&board(fen));
    assert_eq!(proven("k7/8/1K6/8/8/8/7Q/8 w - - 0 1"), Some(Wdl::Win));
    assert_eq!(proven("k7/8/1K6/8/8/8/7Q/8 w - - 10 40"), None);
    assert_eq!(proven("8/8/8/8/8/8/2B5/K1k5 w - - 57 80"), Some(Wdl::Draw));
    let _ = std::fs::remove_dir_all(wdl);
    let _ = std::fs::remove_dir_all(only);
}

/// Datagen can search a line's positions again with the tables, at those its marks name. The
/// capture of the bishop must score as the won ending it leads to, and a position with no mark must
/// get no score.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_re_search_reads_the_tables_where_its_marks_ask() {
    let only = scratch(
        "research",
        &["KBvK.rtbw", "KRvK.rtbw", "KRvKB.rtbw", "KQvK.rtbw"],
    );
    let tables = loaded(&only.display().to_string());
    let fen = "8/8/8/8/8/8/1b2R3/K5k1 w - - 0 1";
    let mut b = board(fen);
    let mut moves = Vec::new();
    for spelled in ["e2b2", "g1f1"] {
        let m = parse_uci(&generate_legal(&b), spelled).expect("legal");
        b.play(m);
        moves.push(m);
    }
    let tt = table();
    let at = (5_000, Switches::default());
    let mut found = Vec::new();
    for marks in [[true, true], [false, true]] {
        let line = (moves.as_slice(), marks.as_slice());
        let mut position = support::position(fen);
        found.push(research(&mut position, line, at, &tt, &tables));
    }
    let _ = std::fs::remove_dir_all(only);
    let [won, behind] = [found[0][0], found[0][1]].map(|s| s.expect("searched"));
    assert!(won > points(0) && is_decisive(won), "{won}");
    assert!(behind < points(0), "{behind}");
    assert_eq!(found[1][0], None);
    assert!(found[1][1].is_some_and(|s| s < points(0)), "{:?}", found[1]);
}

/// The path is split at `:`, or at `;` on Windows, and the other character is part of a directory's
/// name.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn two_directories_split_at_the_platform_s_separator_read_as_one_set() {
    let wdl = wdl_only("dirs-wdl");
    let dtz = scratch(
        "dirs-dtz",
        &[
            "KBvK.rtbz",
            "KNvK.rtbz",
            "KPvK.rtbz",
            "KQvK.rtbz",
            "KRvK.rtbz",
            "KRvKB.rtbz",
        ],
    );
    let (separator, other) = if cfg!(windows) {
        (';', ':')
    } else {
        (':', ';')
    };
    let tables = loaded(&format!("{}{separator}{}", wdl.display(), dtz.display()));
    assert_eq!(tables.files(), 12);
    let mut won = board("8/8/8/3k4/8/8/8/R3K3 w - - 0 1");
    assert!(tables.rank_root(&mut won, &[]).unwrap().decided);
    let (tables, problems) = Tables::load(&format!("{}{other}{}", wdl.display(), dtz.display()), 7);
    assert_eq!(tables.files(), 0);
    assert_eq!(problems.len(), 1, "{problems:?}");
    let _ = std::fs::remove_dir_all(wdl);
    let _ = std::fs::remove_dir_all(dtz);
}

/// A table whose first open failed is not tried again until the path is set again, so a missing
/// file costs one failed open and not one at every probe. Only a failure because too many files
/// were open is tried again.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_table_that_failed_to_open_is_not_opened_again() {
    let dir = scratch("reopen", &["KQvK.rtbw", "KQvK.rtbz"]);
    let tables = loaded(&dir.display().to_string());
    let away = dir.join("KQvK.rtbw.away");
    std::fs::rename(dir.join("KQvK.rtbw"), &away).unwrap();
    let won = board("k7/8/1K6/8/8/8/7Q/8 w - - 0 1");
    assert_eq!(tables.probe_wdl(&won), None);
    std::fs::rename(&away, dir.join("KQvK.rtbw")).unwrap();
    assert_eq!(tables.probe_wdl(&won), None);
    assert_eq!(tables.failures(), 2);
    assert_eq!(
        loaded(&dir.display().to_string()).probe_wdl(&won),
        Some(Wdl::Win)
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// The crate's own scan of a directory stops at the first bad file, so the engine must add the
/// files one at a time.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_bad_file_is_named_and_the_rest_of_its_directory_loads() {
    let only = fixture_set("truncated");
    let path = only.join("KQvK.rtbz");
    let bytes = std::fs::read(&path).unwrap();
    std::fs::write(&path, &bytes[..1000]).unwrap();
    let (tables, problems) = Tables::load(&only.display().to_string(), 7);
    assert_eq!(
        problems,
        vec![format!("{}: unexpected file size", path.display())]
    );
    assert_eq!(tables.files(), fixture_files().len() - 1);
    assert_eq!(
        tables.probe_wdl(&board("k7/8/1K6/8/8/8/7Q/8 w - - 0 1")),
        Some(Wdl::Win)
    );
    let _ = std::fs::remove_dir_all(only);
}

/// The file is removed after loading, so the first probe of it fails inside the search, on
/// whichever thread gets there. It is named once, however many probes fail.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_table_gone_after_loading_is_named_once_whichever_thread_probes_it() {
    let only = fixture_set("gone");
    let mut e = Engine::spawn();
    e.send(&format!(
        "setoption name SyzygyPath value {}",
        only.display()
    ));
    // The root has four pieces, past the limit of three, so only the search below it asks about the
    // rook ending.
    e.send("setoption name SyzygyProbeLimit value 3");
    e.send("setoption name Threads value 2");
    e.sync();
    std::fs::remove_file(only.join("KRvK.rtbw")).unwrap();
    let fen = "8/8/8/8/8/8/1b2R3/K5k1 w - - 0 1";
    e.send(&format!("position fen {fen}"));
    e.send("go depth 6");
    let lines = e.read_until("bestmove ");
    e.quit();
    let named: Vec<&String> = lines
        .iter()
        .filter(|l| l.starts_with("info string Syzygy: "))
        .collect();
    assert_eq!(named.len(), 1, "{lines:?}");
    assert!(named[0].contains("KRvK"), "{named:?}");
    let best = lines.last().and_then(|l| l.split_whitespace().nth(1));
    assert!(
        parse_uci(&generate_legal(&board(fen)), best.unwrap_or_default()).is_some(),
        "{lines:?}"
    );
    let _ = std::fs::remove_dir_all(only);
}

#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_path_set_over_uci_probes_and_an_empty_one_stops() {
    let only = fixture_set("uci");
    let mut e = Engine::spawn();
    e.send(&format!(
        "setoption name SyzygyPath value {}",
        only.display()
    ));
    let said = e.sync();
    let files = fixture_files().len();
    let loaded = |pieces: u32| {
        format!("info string SyzygyPath: {files} table files, probing up to {pieces} pieces")
    };
    assert!(said.iter().any(|l| *l == loaded(4)), "{said:?}");
    e.send("setoption name SyzygyProbeLimit value 3");
    let said = e.sync();
    assert!(said.iter().any(|l| *l == loaded(3)), "{said:?}");
    e.send("position fen 8/8/8/8/8/8/1b2R3/K5k1 w - - 0 1");
    e.send("go depth 4");
    let lines = e.read_until("bestmove ");
    assert!(lines.iter().any(|l| l.contains(" tbhits ")), "{lines:?}");
    e.send("setoption name SyzygyPath value <empty>");
    e.send("go depth 4");
    let lines = e.read_until("bestmove ");
    assert!(lines.iter().all(|l| !l.contains("tbhits")), "{lines:?}");
    e.quit();
    let _ = std::fs::remove_dir_all(only);
}

/// So long that a search which waits for the read fails each test below by a wide margin.
const HELD_MS: &str = "20000";

/// The first opening of a table is held up, as a stalled drive would do. The root is in the tables,
/// so a `go` reads one before it searches.
fn held_up() -> Engine {
    let mut e = Engine::spawn_with(&[("CADENCE_TABLE_OPEN_DELAY_MS", HELD_MS)]);
    e.send(&format!("setoption name SyzygyPath value {}", fixtures()));
    e.send("position fen k7/8/1K6/8/8/8/7Q/8 w - - 0 1");
    e.sync();
    e
}

fn answered(lines: &[String]) -> Move {
    let line = lines.last().expect("a bestmove line");
    let spelled = line
        .split_whitespace()
        .nth(1)
        .unwrap_or_else(|| panic!("{line}"));
    let legal = generate_legal(&board("k7/8/1K6/8/8/8/7Q/8 w - - 0 1"));
    parse_uci(&legal, spelled).unwrap_or_else(|| panic!("{line}: not legal"))
}

/// `stop` waits a limited time for the search, and then the session answers in its place.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn stop_is_answered_while_a_tablebase_read_is_held_up() {
    let (waited, lines) = Engine::within(std::time::Duration::from_secs(60), || {
        let mut e = held_up();
        e.send("go infinite");
        std::thread::sleep(std::time::Duration::from_millis(200));
        let sent = std::time::Instant::now();
        e.send("stop");
        let lines = e.read_until("bestmove ");
        (sent.elapsed(), lines)
    });
    assert!(waited < std::time::Duration::from_secs(3), "{waited:?}");
    answered(&lines);
}

/// No `stop` is sent, so only the move's own deadline can bring the answer.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_timed_search_held_up_in_a_tablebase_read_answers_by_its_deadline() {
    let (waited, lines) = Engine::within(std::time::Duration::from_secs(60), || {
        let mut e = held_up();
        let sent = std::time::Instant::now();
        e.send("go movetime 300");
        let lines = e.read_until("bestmove ");
        (sent.elapsed(), lines)
    });
    assert!(waited < std::time::Duration::from_secs(2), "{waited:?}");
    answered(&lines);
}

#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn quit_ends_a_session_held_up_in_a_tablebase_read() {
    let waited = Engine::within(std::time::Duration::from_secs(60), || {
        let mut e = held_up();
        e.send("go infinite");
        std::thread::sleep(std::time::Duration::from_millis(200));
        let sent = std::time::Instant::now();
        e.quit();
        sent.elapsed()
    });
    assert!(waited < std::time::Duration::from_secs(3), "{waited:?}");
}
