// SPDX-License-Identifier: GPL-3.0-or-later

//! The check extension searches a move that gives check one ply deeper, up to a cap on the ply.

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_core::{MAX_PLY, START_FEN, generate_legal};
use cadence_engine::bench;
use cadence_engine::eval;
use cadence_engine::position::{Position, shipped_net};
use cadence_engine::score::{self, mate_in};
use cadence_engine::search::{
    Limits, checks_from_ahead, child_depth, counted, extension, granted, headroom,
};
use cadence_engine::transposition_table::Table;

use super::{EXTEND_WITHIN, pv_bound, sample};
use crate::support::{self, searched as search, table};

/// Only this test sees exactly where the extension stops. It calls the function directly, so the
/// mates below are what show that the search uses it.
#[test]
fn a_check_extends_by_one_ply_and_nothing_does_past_the_cap() {
    // Level material, so only the cap decides.
    let board = support::position(START_FEN);
    for root_depth in [0u32, 1, 2, 7, 20] {
        let cap = EXTEND_WITHIN * root_depth as usize;
        for ply in 0..cap + 4 {
            assert_eq!(
                extension(&board, false, ply, root_depth),
                0,
                "root depth {root_depth}, ply {ply}: a move that gave no check extended"
            );
            assert_eq!(
                extension(&board, true, ply, root_depth),
                u32::from(ply < cap),
                "root depth {root_depth}, ply {ply}: the cap is {cap}"
            );
        }
    }
}

/// A reduction only makes a line shorter, so no limit applies to it.
#[test]
fn an_extension_is_held_to_the_lines_headroom_and_a_reduction_is_not() {
    for root_depth in [0u32, 1, 2, 7, 20] {
        for taken in 0..root_depth + 3 {
            let room = root_depth.saturating_sub(taken);
            assert_eq!(headroom(taken, root_depth), room, "{root_depth}, {taken}");
            let room = i32::try_from(room).expect("a small headroom");
            for ext in [1, 2] {
                assert_eq!(
                    granted(ext, taken, root_depth),
                    ext.min(room),
                    "root depth {root_depth}, {taken} taken, {ext} asked"
                );
            }
            assert_eq!(granted(0, taken, root_depth), 0);
            assert_eq!(granted(-1, taken, root_depth), -1, "{root_depth}, {taken}");
        }
    }
}

/// If a reduction lowered the count, a line could be extended more than its limit allows.
#[test]
fn the_count_never_falls_and_the_child_is_one_ply_down_moved_by_the_extension() {
    for taken in [0u32, 1, 5, u32::MAX - 2] {
        assert_eq!(counted(taken, 0), taken);
        assert_eq!(counted(taken, 1), taken + 1);
        assert_eq!(counted(taken, 2), taken + 2);
        assert_eq!(counted(taken, -1), taken, "a reduction gave headroom back");
    }
    for depth in 2u32..=20 {
        assert_eq!(child_depth(depth, 0), depth - 1);
        assert_eq!(child_depth(depth, 1), depth);
        assert_eq!(child_depth(depth, 2), depth + 1);
        assert_eq!(child_depth(depth, -1), depth - 2);
    }
    assert_eq!(child_depth(1, 0), 0);
    assert_eq!(child_depth(1, -1), 0);
    assert_eq!(child_depth(0, 0), 0);
}

/// A side with a large lead over a nearly bare king nearly always has another check to give, and
/// extending them all makes the tree far too large. The cases sit on both sides of the two limits:
/// a lead of five pawns, and one minor piece left to the side in check.
#[test]
fn a_check_from_a_side_far_ahead_is_not_extended() {
    for (fen, extended) in [
        // A queen against a bare king.
        ("k7/8/8/8/8/8/8/Q6K b - - 0 1", 0),
        // A queen against a pawn.
        ("k7/7p/8/8/8/8/8/Q6K b - - 0 1", 0),
        // A rook against a bare king, exactly the lead.
        ("k7/8/8/8/8/8/8/R6K b - - 0 1", 0),
        // A rook against a pawn, a pawn short of the lead.
        ("k7/7p/8/8/8/8/8/R6K b - - 0 1", 1),
        // A rook against a queen, from the side behind.
        ("k7/8/8/8/8/8/1q6/R6K b - - 0 1", 1),
        // A queen against a knight, the most a side can hold and still lose the extension.
        ("k7/8/8/8/8/8/1n6/Q6K b - - 0 1", 0),
        // A queen against a bishop.
        ("k7/8/8/8/8/8/1b6/Q6K b - - 0 1", 0),
        // A queen against a knight and two pawns, a pawn short of the lead.
        ("k7/6pp/8/8/8/8/1n6/Q6K b - - 0 1", 1),
        // A queen and a rook against two knights, eight ahead.
        ("k7/8/8/8/8/8/1nn5/Q5RK b - - 0 1", 1),
        // A queen and a rook against a rook, nine ahead.
        ("k7/8/8/8/8/8/1r6/Q5RK b - - 0 1", 1),
        // Two queens against a queen, nine ahead.
        ("k7/8/8/8/8/8/1q6/QQ5K b - - 0 1", 1),
    ] {
        let board = support::position(fen);
        assert!(board.in_check(), "{fen}: no check to extend");
        assert_eq!(checks_from_ahead(&board), extended == 0, "{fen}: the lead");
        assert_eq!(
            extension(&board, true, 1, 10),
            extended,
            "{fen}: the extension"
        );
    }
}

/// The limit sits between the 378,693 nodes this takes when a side far ahead is not extended and
/// the 637,665 it takes otherwise. Other queen endings pass 100,000,000 without that rule.
#[test]
fn the_benchs_queen_ending_stays_small() {
    const FEN: &str = "8/2k5/8/8/8/8/1Q6/K7 w - - 0 1";
    assert!(
        bench::positions().contains(&FEN),
        "{FEN} has left the bench"
    );
    let stop = AtomicBool::new(false);
    let tt = Table::new(bench::HASH_MB).expect("a bench-sized table");
    let net = shipped_net().expect("the net this build ships");
    let board = Board::from_fen(FEN).expect("the bench's queen ending");
    let mut s = support::search(Limits::depth(bench::DEPTH), &stop, &tt);
    let _ = s.run(&mut Position::scored_by(board, net), &mut std::io::sink());
    assert!(
        s.nodes() < 500_000,
        "{} nodes, where the bound took 378,693 and no bound 637,665",
        s.nodes()
    );
}

/// With the extension these mates are found at depths 2 and 3, and without it they need 3 and 5,
/// because quiescence does not search quiet checks. Extending by two plies finds both a depth
/// earlier, and extending every move finds the second, so either fails the second assertion.
#[test]
fn a_mate_by_quiet_checks_is_found_at_the_depth_the_extension_buys() {
    // `mate` counts moves and not plies.
    for (fen, mate, depth) in [
        // Qd8+ Bxd8, then Re8#.
        (
            "r1b2k1r/ppp1bppp/8/1B1Q4/5q2/2P5/PP1P1PPP/R3R1K1 w - - 0 1",
            2,
            2,
        ),
        // Nh6+ Kh8, Qg8+ Rxg8, then Nf7#.
        ("5rk1/5Npp/8/8/8/1Q6/8/6K1 w - - 0 1", 3, 3),
    ] {
        let mut b = support::position(fen);
        let r = search(&mut b, Limits::depth(depth));
        assert_eq!(
            r.score,
            mate_in(2 * mate - 1),
            "{fen}: depth {depth} scored {} and not mate {mate}",
            score::uci(r.score)
        );
        let r = search(&mut b, Limits::depth(depth - 1));
        assert!(
            !score::is_mate(r.score),
            "{fen}: depth {} already scored {}, so the extension is too large \
             or is not conditioned on the check",
            depth - 1,
            score::uci(r.score)
        );
    }
}

#[test]
fn no_line_runs_past_the_ply_the_extension_stops_at() {
    let checking = [
        // A queen against a bare king: there is nearly always another check to give.
        "7k/8/8/8/8/8/8/Q6K w - - 0 1",
        // Two queens, two exposed kings, and checks for both sides.
        "1q5k/8/8/8/8/8/8/1Q5K w - - 0 1",
        // A rook and a queen loose around a king on an open board.
        "8/8/4k3/8/8/2Q5/8/4K2R w - - 0 1",
    ];
    for fen in checking.iter().map(|f| (*f).to_string()).chain(sample()) {
        let mut b = support::position(&fen);
        for depth in [1u32, 2, 4] {
            let r = search(&mut b, Limits::depth(depth));
            assert!(
                r.pv.len() <= pv_bound(depth),
                "{fen}: depth {depth} reported a {}-move line, past {}",
                r.pv.len(),
                pv_bound(depth)
            );
            assert!(
                r.best.is_null() || generate_legal(&b).contains(r.best),
                "{fen}: depth {depth} returned a move the position does not have"
            );
        }
    }
}

/// Only an extended line can reach `MAX_PLY` with depth still to go, and no search here
/// goes that deep, so the test calls the node there directly. The arrays kept for each ply end
/// there, and in release a read past them aborts the process.
#[test]
fn an_interior_node_at_the_ply_bound_answers_instead_of_running_off_its_arrays() {
    let stop = AtomicBool::new(false);
    let tt = table();
    for fen in sample() {
        let mut b = support::position(&fen);
        // Past the bound as well as at it, so testing for equality alone would fail.
        for ply in [MAX_PLY, MAX_PLY + 1, MAX_PLY + 64] {
            for depth in [1u32, 2, 8] {
                let mut s = support::search(Limits::default(), &stop, &tt);
                let score = s.node(&mut b, depth, ply);
                assert_eq!(
                    score,
                    eval::evaluate(&b),
                    "{fen}: ply {ply} depth {depth} did not stand on the evaluation"
                );
                assert_eq!(s.nodes(), 1, "{fen}: ply {ply} depth {depth} searched on");
                assert_eq!(b.ply(), 0, "{fen}: ply {ply} depth {depth} made a move");
            }
        }
    }
}

/// A bound one ply too early would pass the test above and cut off the last ply where moves are
/// still searched, which nothing at bench depth reaches.
#[test]
fn the_deepest_ply_a_search_reaches_is_still_searched() {
    let stop = AtomicBool::new(false);
    let tt = table();
    for fen in sample() {
        // The sample holds the start position twice, so a table kept between positions would answer
        // the second from the first.
        tt.clear();
        let mut b = support::position(&fen);
        let mut s = support::search(Limits::default(), &stop, &tt);
        let _ = s.node(&mut b, 1, MAX_PLY - 1);
        assert!(s.nodes() > 1, "{fen}: ply {} searched nothing", MAX_PLY - 1);
        assert_eq!(b.ply(), 0, "{fen}: board left off its root");
    }
}
