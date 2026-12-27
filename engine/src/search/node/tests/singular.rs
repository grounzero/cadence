// SPDX-License-Identifier: GPL-3.0-or-later

//! The limit on a line's extensions and the singular question, read from the record of calls.

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_core::{MAX_PLY, Move, generate_legal, parse_uci};

use super::{BETA, DEPTH, HIGH, MIDDLEGAME, at, searcher};
use crate::correction_history::CorrectionKeys;
use crate::eval;
use crate::position::Position;
use crate::score::{self, ABORTED, INFINITE, Score};
use crate::search::{Call, Expected, Limits, Search, singular_beta, verification_depth};
use crate::transposition_table::{Bound, Table};
use crate::tune::{PARAMS, Tunable, Tunables};

fn asking() -> Tunables {
    asked_from(Tunables::DEFAULT.get(Tunable::SingularDepth))
}

/// The rook keeps the side in check from being nearly bare, so all the queen's checks are extended.
const CHECKS: &str = "6k1/8/8/8/3q4/8/5PPP/6KR w - - 0 1";

/// `taken` is the number of extensions the line has when it reaches the node. The window is so high
/// that no move ends the node, and a move that gives check is neither reduced nor skipped, so every
/// check is searched.
fn checking_children(taken: u32) -> Vec<Call> {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    search.tunables = asking();
    let (mut board, m) = position_and_move(CHECKS, "h2h3");
    search.root_depth = 4;
    search.make(&mut board, 0, m);
    let checks: Vec<Move> = generate_legal(&board)
        .iter()
        .filter(|&c| board.gives_check(c))
        .collect();
    assert!(checks.len() >= 3, "too few checks: {checks:?}");
    search.extensions[1] = taken;
    let _ = search.negamax(&mut board, 3, 1, HIGH, score::above(HIGH), Expected::Cut);
    let children: Vec<Call> = at(&search, 2)
        .into_iter()
        .filter(|c| checks.contains(&c.moved))
        .collect();
    assert_eq!(children.len(), checks.len(), "a check was not searched");
    children
}

/// The root depth is four, so a count of three leaves room for one more ply and a count of four
/// leaves none.
#[test]
fn a_line_at_its_cap_takes_no_check_extension() {
    for c in checking_children(3) {
        assert_eq!((c.depth, c.extensions), (3, 4), "below the cap: {c:?}");
    }
    for c in checking_children(4) {
        assert_eq!((c.depth, c.extensions), (2, 4), "at the cap: {c:?}");
    }
}

/// The 7 stands for a count left by another line, which the null move must replace with its own
/// node's.
#[test]
fn the_null_moves_child_takes_its_parents_count() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    let (mut board, m) = position_and_move(MIDDLEGAME, "h2h3");
    search.root_depth = DEPTH;
    search.make(&mut board, 0, m);
    search.extensions[1] = 3;
    search.extensions[2] = 7;
    search.heuristics.evals[1] = Some(score::raised_by(BETA, 200));
    let _ = search.null_move(&mut board, DEPTH, 1, score::below(BETA), BETA, false);
    assert!(
        search.stats.null_attempts.get() > 0,
        "the null move was refused"
    );
    let read: Vec<_> = at(&search, 2).iter().map(|c| c.extensions).collect();
    assert_eq!(read, [3]);
}

/// The 7 stands for a count left by another line, which `ProbCut` must replace with its own node's.
#[test]
fn probcuts_child_takes_its_parents_count() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    let root = Board::from_fen(QUEEN_HANGS).expect("the hanging queen");
    let static_eval = eval::evaluate(&root);
    let mut board = Position::new(root);
    search.root_depth = 6;
    search.heuristics.evals[0] = Some(static_eval);
    search.extensions[0] = 2;
    search.extensions[1] = 7;
    let beta = static_eval;
    let cut = search.probcut(&mut board, 6, 0, score::below(beta), beta, Expected::Cut);
    assert!(cut.is_some(), "the capture did not cut");
    let read: Vec<_> = at(&search, 1).iter().map(|c| c.extensions).collect();
    assert_eq!(read, [2]);
}

/// The 7s stand for counts left by an earlier search, which this one must not start from. With the
/// handcrafted evaluation's constants the count has no limit of its own, but a line still cannot be
/// extended more often than it has plies.
#[test]
fn the_gates_entry_starts_every_line_at_no_extension() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    let mut board = Position::new(Board::from_fen(CHECKS).expect("the loose queen"));
    search.extensions = [7; MAX_PLY + 1];
    let _ = search.node(&mut board, 3, 0);
    let calls = search.calls();
    assert!(calls.len() > 1, "nothing searched below the entry");
    for c in calls {
        let ply = u32::try_from(c.ply).expect("a small ply");
        assert!(c.extensions <= ply, "{c:?}");
    }
}

const BACK_RANK: &str = "6k1/5ppp/8/8/8/8/8/R5K1 w - - 0 1";
const QUEEN_HANGS: &str = "4k3/8/8/3q4/4P3/8/8/4K3 w - - 0 1";
/// Here the pawn also gives check when it takes the queen.
const QUEEN_HANGS_CHECKING: &str = "8/8/2k5/3q4/4P3/8/8/4K3 w - - 0 1";
const QUEEN_HANGS_TWICE: &str = "4k3/8/8/3q4/2P1P3/8/8/4K3 w - - 0 1";

fn position_and_move(fen: &str, uci: &str) -> (Position, Move) {
    let root = Board::from_fen(fen).expect("a position");
    let m = parse_uci(&generate_legal(&root), uci).expect("a legal move");
    (Position::new(root), m)
}

/// The second search is the control. It searches the same node to the same depth with no move left
/// out, and must find the mate.
#[test]
fn the_verification_never_searches_the_move_it_leaves_out() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    let (mut board, mate) = position_and_move(BACK_RANK, "a1a8");
    search.root_depth = 9;
    let v = search.singular(&mut board, 9, 1, mate, score::points(1_000), Expected::Cut);
    assert!(!score::is_decisive(v), "{v}");
    let below = at(&search, 2);
    assert!(below.len() > 3, "too few moves searched");
    assert!(
        below.iter().all(|c| c.moved != mate),
        "the mate was searched"
    );

    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    let (mut board, _) = position_and_move(BACK_RANK, "a1a8");
    search.root_depth = 9;
    let at_depth = verification_depth(9);
    let (alpha, beta) = (score::points(999), score::points(1_000));
    let v = search.negamax(&mut board, at_depth, 1, alpha, beta, Expected::Cut);
    assert!(score::is_decisive(v), "the control found no mate: {v}");
    assert!(at(&search, 2).iter().any(|c| c.moved == mate));
}

/// The entry is exact and deep enough to answer the verification at once, so reading it would show
/// in the score.
#[test]
fn the_excluded_node_neither_probes_nor_stores() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    let (mut board, mate) = position_and_move(BACK_RANK, "a1a8");
    let key = board.key();
    let depth = u8::try_from(verification_depth(9)).expect("a small depth");
    tt.store(key, mate, 7_777, depth, Bound::Exact);
    let planted = tt.probe(key).expect("the planted entry");
    search.root_depth = 9;
    let v = search.singular(&mut board, 9, 1, mate, score::points(1_000), Expected::Cut);
    assert_ne!(
        v,
        score::from_tt(7_777, 1),
        "the planted entry answered the verification"
    );
    assert_eq!(
        tt.probe(key),
        Some(planted),
        "the verification overwrote the entry"
    );
}

type Counted = fn(&Search) -> u64;

fn null_attempts(s: &Search) -> u64 {
    s.stats.null_attempts.get()
}

fn iir_nodes(s: &Search) -> u64 {
    s.stats.iir_nodes.get()
}

fn probcut_attempts(s: &Search) -> u64 {
    s.stats.probcut_attempts.get()
}

/// Both ways search the node to the depth of a verification, so that only the move left out
/// differs. `offset` places the window above or below the node's own evaluation.
fn verified_or_plain(depth: u32, offset: i32, verified: bool, read: Counted) -> u64 {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    let (mut board, m) = position_and_move(MIDDLEGAME, "h2h3");
    search.root_depth = depth;
    search.make(&mut board, 0, m);
    let eval = eval::evaluate(&board);
    let s_beta = score::raised_by(eval, offset);
    if verified {
        let left_out = generate_legal(&board).as_slice()[0];
        search.heuristics.evals[1] = Some(eval);
        let _ = search.singular(&mut board, depth, 1, left_out, s_beta, Expected::Cut);
    } else {
        let at = verification_depth(depth);
        let _ = search.negamax(
            &mut board,
            at,
            1,
            score::below(s_beta),
            s_beta,
            Expected::Cut,
        );
    }
    read(&search)
}

/// The depths are chosen so that no node further down can add to the counts. The plain search is
/// the control, and must use each rule.
#[test]
fn the_excluded_node_takes_no_null_move_probcut_or_iterative_reduction() {
    let cases: [(&str, u32, i32, Counted); 3] = [
        ("null move", 3, -50, null_attempts),
        ("iterative reduction", 9, 100, iir_nodes),
        ("capture probe", 11, 100, probcut_attempts),
    ];
    for (rule, depth, offset, read) in cases {
        assert!(
            verified_or_plain(depth, offset, false, read) > 0,
            "{rule}: the control"
        );
        assert_eq!(verified_or_plain(depth, offset, true, read), 0, "{rule}");
    }
}

/// With no move left out, the stored entry would raise the question again at the verification's own
/// depth.
#[test]
fn the_excluded_node_asks_no_question_of_its_own() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    search.tunables = asking();
    let (mut board, m) = position_and_move(MIDDLEGAME, "h2h3");
    search.root_depth = 17;
    search.make(&mut board, 0, m);
    let eval = eval::evaluate(&board);
    let legal = generate_legal(&board);
    let (left_out, named) = (legal.as_slice()[0], legal.as_slice()[1]);
    let stored = score::to_tt(eval, 1);
    tt.store(board.key(), named, stored, 17, Bound::Lower);
    search.heuristics.evals[1] = Some(eval);
    let s_beta = score::raised_by(eval, 100);
    let _ = search.singular(&mut board, 17, 1, left_out, s_beta, Expected::Cut);
    assert_eq!(search.stats.singular_tests.get(), 1);
}

/// The node still needs its own evaluation after the verification. The second search starts with a
/// move left out at every ply, as an earlier search might leave it, and must still try that move.
#[test]
fn the_nodes_state_survives_its_verification() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    let (mut board, mate) = position_and_move(BACK_RANK, "a1a8");
    search.root_depth = 9;
    search.heuristics.evals[1] = Some(score::points(123));
    let _ = search.singular(&mut board, 9, 1, mate, score::points(1_000), Expected::Cut);
    assert_eq!(search.heuristics.evals[1], Some(score::points(123)));
    assert!(search.excluded.iter().all(|m| m.is_null()));

    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    search.excluded = [mate; MAX_PLY];
    let _ = search.node(&mut board, 2, 0);
    assert!(
        at(&search, 1).iter().any(|c| c.moved == mate),
        "a planted exclusion hid the move"
    );
}

/// A singular move that gives check is not counted in `singular_extensions`, because the check
/// would have extended it anyway.
#[test]
fn a_singular_move_takes_one_ply_however_it_is_granted() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = Search::new(&stop, &tt);
    search.tunables = asking();
    search.root_depth = 8;
    let board = Board::from_fen(MIDDLEGAME).expect("the middlegame");
    for (check, verdict, want) in [(false, 0, 0), (true, 0, 1), (false, 1, 1), (true, 1, 1)] {
        search.extensions[3] = 2;
        assert_eq!(
            search.extend(&board, check, verdict, 3),
            want,
            "{check} {verdict}"
        );
        assert_eq!(search.extensions[4], 2 + want.unsigned_abs());
        search.extensions[3] = 8;
        assert_eq!(
            search.extend(&board, check, verdict, 3),
            0,
            "at the cap: {check} {verdict}"
        );
    }
    assert_eq!(search.stats.singular_extensions.get(), 1);
}

/// The ply a doubted move loses must not be counted as an extension given back, or a line could be
/// extended past its limit later.
#[test]
fn a_doubted_table_move_loses_a_ply_unless_it_gives_check() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = Search::new(&stop, &tt);
    search.tunables = asking();
    search.root_depth = 8;
    let board = Board::from_fen(MIDDLEGAME).expect("the middlegame");
    for taken in [2, 8] {
        search.extensions[3] = taken;
        assert_eq!(search.extend(&board, false, -1, 3), -1, "{taken} taken");
        assert_eq!(search.extensions[4], taken, "{taken} taken");
    }
    search.extensions[3] = 2;
    assert_eq!(search.extend(&board, true, -1, 3), 1);
}

/// The limit on the count of extensions comes with the singular question, so with the question off
/// a check is extended past it. The limit on the ply applies either way.
#[test]
fn the_handcrafted_set_neither_asks_nor_caps() {
    let lower = (Bound::Lower, 500);
    let found = below_a_table_move(QUEEN_HANGS, lower, 11, Tunables::HCE, HIGH_WINDOW);
    assert_eq!(found.tests, 0);
    assert_eq!(depths_of(&found.calls, found.table_move), [10]);
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = Search::new(&stop, &tt);
    search.root_depth = 8;
    search.extensions[3] = 8;
    let board = Board::from_fen(MIDDLEGAME).expect("the middlegame");
    assert_eq!(search.extend(&board, true, 0, 3), 1);
}

/// A queen's check on a bare king is not extended for being a check, because there is nearly always
/// another to give. A singular move is extended for a different reason, which still holds.
#[test]
fn a_singular_check_from_far_ahead_still_takes_its_ply() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = Search::new(&stop, &tt);
    search.tunables = asking();
    search.root_depth = 8;
    let board = Board::from_fen("k7/8/8/8/8/8/8/Q6K b - - 0 1").expect("a queen's check");
    assert!(board.in_check(), "no check to extend");
    for (verdict, want) in [(-1, 0), (0, 0), (1, 1)] {
        search.extensions[3] = 2;
        assert_eq!(search.extend(&board, true, verdict, 3), want, "{verdict}");
    }
    assert_eq!(search.stats.singular_extensions.get(), 1);
}

/// Built on the handcrafted evaluation's constants, which stay fixed, so that tuning a net's search
/// does not break these tests.
fn asked_from(depth: i32) -> Tunables {
    let mut tunables = Tunables::HCE;
    let param = &PARAMS[Tunable::SingularDepth as usize];
    param.set(&mut tunables, depth);
    tunables
}

/// `calls` holds only those one ply below the node, and `stored` says whether the node changed its
/// table entry.
struct Below {
    calls: Vec<Call>,
    table_move: Move,
    tests: u64,
    value: Score,
    multicuts: u64,
    stored: bool,
}

/// The node is searched at ply 1, because the root never asks the singular question.
fn below_a_table_move(
    fen: &str,
    (bound, stored_score): (Bound, i16),
    depth: u32,
    tunables: Tunables,
    window: (Score, Score),
) -> Below {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    search.tunables = tunables;
    let (mut board, capture) = position_and_move(fen, "e4d5");
    let key = board.key();
    let stored = u8::try_from(depth - 1).expect("a small depth");
    tt.store(key, capture, stored_score, stored, bound);
    let planted = tt.probe(key);
    search.root_depth = depth;
    let kind = if window.1 > score::above(window.0) {
        Expected::Pv
    } else {
        Expected::Cut
    };
    let value = search.negamax(&mut board, depth, 1, window.0, window.1, kind);
    Below {
        calls: at(&search, 2),
        table_move: capture,
        tests: search.stats.singular_tests.get(),
        value,
        multicuts: search.stats.multicut_cutoffs.get(),
        stored: tt.probe(key) != planted,
    }
}

fn depths_of(calls: &[Call], m: Move) -> Vec<u32> {
    calls
        .iter()
        .filter(|c| c.moved == m && c.verifying == 0)
        .map(|c| c.depth)
        .collect()
}

/// The upper bound is the control. It says only that the move is worth no more than the stored
/// score, so it must not raise the question.
#[test]
fn a_single_holding_move_is_searched_a_ply_deeper() {
    for depth in [8, 11] {
        let lower = (Bound::Lower, 500);
        let found = below_a_table_move(QUEEN_HANGS, lower, depth, asking(), HIGH_WINDOW);
        assert_eq!(found.tests, 1, "depth {depth}");
        assert_eq!(depths_of(&found.calls, found.table_move), [depth]);
        let outer: Vec<&Call> = found
            .calls
            .iter()
            .filter(|c| c.verifying == 0 && c.moved != found.table_move)
            .collect();
        assert!(outer.len() > 3, "depth {depth}: too few other moves");
        assert!(outer.iter().all(|c| c.depth < depth), "{outer:?}");
        let verified = found.calls.iter().filter(|c| c.verifying == 1).count();
        assert!(verified > 0, "depth {depth}: no move verified");

        let upper = (Bound::Upper, 500);
        let found = below_a_table_move(QUEEN_HANGS, upper, depth, asking(), HIGH_WINDOW);
        assert_eq!(found.tests, 0);
        assert_eq!(depths_of(&found.calls, found.table_move), [depth - 1]);
    }
}

/// Far above what the node is worth, so that no move ends it and every move is searched.
const HIGH_WINDOW: (Score, Score) = (HIGH, score::above(HIGH));

#[test]
fn a_singular_table_move_that_checks_is_extended_once() {
    let lower = (Bound::Lower, 500);
    let found = below_a_table_move(QUEEN_HANGS_CHECKING, lower, 8, asking(), HIGH_WINDOW);
    assert_eq!(found.tests, 1);
    assert_eq!(depths_of(&found.calls, found.table_move), [8]);
}

/// Either pawn can take the queen, so leaving one capture out does not lower the score.
#[test]
fn two_moves_that_hold_take_a_ply_from_the_table_move_at_a_cut_node() {
    let lower = (Bound::Lower, 100);
    let found = below_a_table_move(QUEEN_HANGS_TWICE, lower, 4, asked_from(4), HIGH_WINDOW);
    assert_eq!((found.tests, found.multicuts), (1, 0));
    assert_eq!(depths_of(&found.calls, found.table_move), [2]);
}

/// Depth 4 is too shallow for `ProbCut`, which would otherwise end the node first.
#[test]
fn two_moves_beating_beta_return_the_verified_score_unstored() {
    let s_beta = singular_beta(
        score::from_tt(100, 1),
        4,
        Tunables::HCE.get(Tunable::SingularMargin),
    );
    let lower = (Bound::Lower, 100);
    let window = (score::below(s_beta), s_beta);
    let found = below_a_table_move(QUEEN_HANGS_TWICE, lower, 4, asked_from(4), window);
    assert_eq!((found.tests, found.multicuts), (1, 1));
    assert_eq!(found.value, verified_without(TWO_CAPTURES, 100));
    assert!(found.value > s_beta, "the two scores do not differ here");
    assert!(
        found.calls.iter().all(|c| c.verifying == 1),
        "a move was searched outside the verification: {:?}",
        found.calls
    );
    assert!(
        found.calls.iter().all(|c| c.moved != found.table_move),
        "the table's move was searched"
    );
    assert!(!found.stored, "the node stored over the entry");
}

/// The node limit stops the search at the verification's first move. Nothing may be stored from the
/// stopped search, and no move may stay marked as left out.
#[test]
fn a_stop_inside_the_verification_aborts_the_node() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    search.tunables = asking();
    let (mut board, capture) = position_and_move(QUEEN_HANGS, "e4d5");
    let key = board.key();
    tt.store(key, capture, 500, 8, Bound::Lower);
    let planted = tt.probe(key).expect("the planted entry");
    search.set_limits(Limits {
        nodes: Some(3),
        ..Limits::default()
    });
    search.root_depth = 9;
    let v = search.negamax(&mut board, 9, 1, HIGH, score::above(HIGH), Expected::Cut);
    assert_eq!(
        (v, search.run.aborted, search.stats.singular_tests.get()),
        (ABORTED, true, 1)
    );
    let last = search.calls().last().expect("a call");
    assert_eq!(
        (last.ply, last.verifying),
        (2, 1),
        "the stop fell outside it"
    );
    assert!(search.excluded.iter().all(|m| m.is_null()));
    assert_eq!(tt.probe(key), Some(planted));

    // Asked directly, the answer must be the stop and not that the move is singular.
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    search.tunables = asking();
    tt.store(key, capture, 500, 8, Bound::Lower);
    search.set_limits(Limits {
        nodes: Some(2),
        ..Limits::default()
    });
    search.root_depth = 9;
    let hit = tt.probe(key);
    let verdict = search.singular_verdict(&mut board, hit, 9, 1, Expected::Cut, (HIGH, INFINITE));
    assert!(search.run.aborted, "the stop was not reached");
    assert_eq!(
        verdict,
        Err(ABORTED),
        "an aborted verification read as a verdict"
    );
}

/// The evaluation is set so high that reverse futility would end a plain node here. The move left
/// out is the only legal one, or the only one that escapes mate in one, so no other move can hold.
#[test]
fn a_verification_is_not_answered_by_the_static_margin() {
    for (fen, only, eval, s_beta) in [
        ("6k1/8/8/7P/8/8/2q5/K7 w - - 0 1", "h5h6", 2_000, 500),
        (
            "1B1N2k1/5ppp/8/R4R2/4q3/8/5PPP/6Kb w - - 0 1",
            "g1f1",
            1_000,
            100,
        ),
    ] {
        let stop = AtomicBool::new(false);
        let tt = Table::new(1).expect("a one mebibyte table");
        let mut search = searcher(&stop, &tt);
        let (mut board, m) = position_and_move(fen, only);
        search.root_depth = 9;
        search.heuristics.evals[1] = Some(score::points(eval));
        let s_beta = score::points(s_beta);
        let v = search.singular(&mut board, 9, 1, m, s_beta, Expected::Cut);
        assert!(v < s_beta, "{fen}: {v} with no other move that holds");
    }
}

/// The other capture does reach the singular beta here, so only the rule against mate scores can
/// refuse the cut.
#[test]
fn multicut_refuses_a_decided_beta() {
    let beta = score::mated_in(20);
    let window = (score::below(beta), beta);
    let lower = (Bound::Lower, 100);
    let found = below_a_table_move(QUEEN_HANGS_TWICE, lower, 4, asked_from(4), window);
    assert_eq!((found.tests, found.multicuts), (1, 0));
}

/// The first three queen checks have one legal answer each, stored as the table move and so
/// singular, and with the checks' own extensions they use up all the room a line has. The
/// handcrafted evaluation's constants, which extend only the checks, are the control.
#[test]
fn no_line_below_a_fully_stored_node_passes_its_line_plies() {
    const FEN: &str = "7q/8/8/8/1Q6/3K4/8/2k5 w - - 82 120";
    const LINE: [&str; 18] = [
        "b4d2", "c1b1", "d2c2", "b1a1", "c2c1", "a1a2", "c1c4", "a2a3", "c4a6", "a3b4", "a6b7",
        "b4c5", "b7c8", "c5d6", "c8f8", "d6d7", "f8e8", "d7c7",
    ];
    let reach = usize::try_from(crate::search::depth::line_plies(8)).expect("a small count");
    for tunables in [Tunables::HCE, asking()] {
        let stop = AtomicBool::new(false);
        let tt = Table::new(1).expect("a one mebibyte table");
        let mut walk = Position::new(Board::from_fen(FEN).expect("a position"));
        for (i, uci) in LINE.iter().enumerate() {
            let m = parse_uci(&generate_legal(&walk), uci).expect("a legal move");
            let (depth, bound) = match i {
                1 => (7, Bound::Lower),
                3 => (6, Bound::Lower),
                5 => (5, Bound::Lower),
                _ => (1, Bound::Upper),
            };
            tt.store(walk.key(), m, 0, depth, bound);
            walk.make_move(m);
        }
        let mut search = searcher(&stop, &tt);
        search.tunables = tunables;
        search.root_depth = 16;
        search.set_limits(Limits {
            nodes: Some(25),
            ..Limits::default()
        });
        let mut board = Position::new(Board::from_fen(FEN).expect("a position"));
        let _ = search.negamax(&mut board, 8, 8, HIGH, score::above(HIGH), Expected::All);
        let past = search.calls().iter().find(|c| c.ply - 8 > reach);
        assert!(past.is_none(), "{past:?}");
    }
}

/// A verification with no depth would be answered by the very entry that raised the question, and
/// the node would be cut as if a second move held.
#[test]
fn a_shallow_question_is_not_answered_by_its_own_entry() {
    for (depth, shallowest) in [(1, 1), (2, 2)] {
        let margin = Tunables::HCE.get(Tunable::SingularMargin);
        let s_beta = singular_beta(score::from_tt(100, 1), depth, margin);
        let window = (score::below(s_beta), s_beta);
        let lower = (Bound::Lower, 100);
        let found = below_a_table_move(QUEEN_HANGS, lower, depth, asked_from(shallowest), window);
        assert_eq!((found.tests, found.multicuts), (1, 0), "depth {depth}");
    }
}

/// The verified score cuts on its own, although the singular beta does not reach `beta`. One point
/// higher and it no longer does.
#[test]
fn a_verified_score_cuts_above_the_singular_beta() {
    let v = verified_without(TWO_CAPTURES, 100);
    let (verdict, multicuts, s_beta) = verdict_on_two_captures(v, INFINITE, Expected::Cut);
    assert!(s_beta < v, "the singular beta cuts here too");
    assert_eq!((verdict, multicuts), (Err(v), 1));
    let beta = score::above(v);
    let (verdict, multicuts, _) = verdict_on_two_captures(beta, INFINITE, Expected::Cut);
    assert_eq!((verdict, multicuts), (Ok(-1), 0));
}

/// The rook on the b-file mates as well. The stored score is above anything but a mate, so that the
/// verification cannot stop on an ordinary move first.
#[test]
fn a_verified_mate_gives_only_the_singular_beta() {
    const TWO_MATES: (&str, &str) = ("6k1/5ppp/8/8/8/8/8/RR4K1 w - - 0 1", "a1a8");
    const STORED: i16 = 2_000;
    assert!(score::is_decisive(verified_without(TWO_MATES, STORED)));
    let s_beta = s_beta_of(STORED);
    for (beta, want, cuts) in [(s_beta, Err(s_beta), 1), (score::above(s_beta), Ok(-1), 0)] {
        let window = (beta, INFINITE);
        let (verdict, multicuts, _) = verdict_on(TWO_MATES, STORED, window, Expected::Cut);
        assert_eq!((verdict, multicuts), (want, cuts), "beta {beta}");
    }
}

/// `ABORTED` is higher than every real score, so it would look like a cut if the stop were not
/// checked first. `beta` is set below the singular beta, so that no other rule refuses the cut.
#[test]
fn a_stop_under_a_negative_singular_beta_is_not_read_as_a_cut() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    search.tunables = asking();
    let (mut board, capture) = position_and_move(QUEEN_HANGS, "e4d5");
    let key = board.key();
    tt.store(key, capture, -500, 8, Bound::Lower);
    search.set_limits(Limits {
        nodes: Some(2),
        ..Limits::default()
    });
    search.root_depth = 9;
    let hit = tt.probe(key);
    let beta = score::points(-600);
    let verdict = search.singular_verdict(&mut board, hit, 9, 1, Expected::Cut, (beta, INFINITE));
    assert!(search.run.aborted, "the stop was not reached");
    assert_eq!(verdict, Err(ABORTED));
}

/// The same result is tried at a plain node and then with a move left out. The verifications at the
/// end show that a real search keeps to the rule.
#[test]
fn the_excluded_node_learns_no_correction() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    let (mut board, m) = position_and_move(MIDDLEGAME, "h2h3");
    search.root_depth = 3;
    search.make(&mut board, 0, m);
    let eval = eval::evaluate(&board);
    search.heuristics.evals[1] = Some(eval);
    let keys = CorrectionKeys::of(&board);
    let us = board.side_to_move();
    let legal = generate_legal(&board);
    let quiet = legal.iter().find(|m| !m.is_noisy()).expect("a quiet move");
    let best = score::raised_by(eval, 50);
    // The control: the correction learns from a quiet best move whose score differs from the
    // evaluation.
    search.remember_correction(&keys, us, 1, best, quiet, Bound::Exact, 3);
    assert_eq!(
        search.stats.corrhist_updates.get(),
        1,
        "the control learned nothing"
    );
    search.heuristics.corrhist.clear();
    search.excluded[1] = quiet;
    search.remember_correction(&keys, us, 1, best, quiet, Bound::Exact, 3);
    search.excluded[1] = Move::NULL;
    assert_eq!(
        search.stats.corrhist_updates.get(),
        1,
        "the excluded node learned"
    );
    for offset in [-300, -100, 100, 300] {
        let s_beta = score::raised_by(eval, offset);
        let _ = search.singular(&mut board, 3, 1, legal.as_slice()[0], s_beta, Expected::Cut);
    }
    assert_eq!(
        search.stats.corrhist_updates.get(),
        1,
        "a verification learned"
    );
    assert!(search.heuristics.corrhist.is_clear());
}

/// A move is left out at one ply only, so the same position further down the line must still try
/// it.
#[test]
fn an_exclusion_holds_at_its_own_ply_alone() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    let (mut board, mate) = position_and_move(BACK_RANK, "a1a8");
    search.root_depth = 9;
    search.excluded[1] = mate;
    let v = search.negamax(&mut board, 2, 3, -INFINITE, INFINITE, Expected::Pv);
    assert!(score::is_decisive(v), "no mate found at ply three: {v}");
    assert!(
        at(&search, 4).iter().any(|c| c.moved == mate),
        "the mate was left out at ply three"
    );
}

/// The fifty-move checks work out the longest line from the depth a node is stored at, so a
/// shortened node must not allow longer ones.
#[test]
fn a_shortened_node_holds_its_lines_to_the_shortened_depth() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    search.tunables = asking();
    let (mut board, m) = position_and_move(MIDDLEGAME, "h2h3");
    search.root_depth = 16;
    search.make(&mut board, 0, m);
    search.set_limits(Limits {
        nodes: Some(50),
        ..Limits::default()
    });
    let _ = search.negamax(&mut board, 9, 1, HIGH, score::above(HIGH), Expected::Cut);
    assert!(search.stats.iir_nodes.get() > 0, "no node was shortened");
    assert_eq!(search.reach[1], 9 - search.iir_plies);
}

/// A position and the table move in it that a question is asked about.
const TWO_CAPTURES: (&str, &str) = (QUEEN_HANGS_TWICE, "e4d5");

fn s_beta_of(stored: i16) -> Score {
    let margin = Tunables::HCE.get(Tunable::SingularMargin);
    singular_beta(score::from_tt(stored, 1), 4, margin)
}

/// Asks for the verdict directly, because in a whole search another rule could end the node first.
/// `window` is the node's beta and the ceiling the tablebases set.
fn verdict_on(
    (fen, uci): (&str, &str),
    stored: i16,
    window: (Score, Score),
    kind: Expected,
) -> (Result<i32, Score>, u64, Score) {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    search.tunables = asked_from(4);
    let (mut board, held) = position_and_move(fen, uci);
    let key = board.key();
    tt.store(key, held, stored, 3, Bound::Lower);
    search.root_depth = 4;
    let hit = tt.probe(key);
    let verdict = search.singular_verdict(&mut board, hit, 4, 1, kind, window);
    let multicuts = search.stats.multicut_cutoffs.get();
    (verdict, multicuts, s_beta_of(stored))
}

fn verdict_on_two_captures(
    beta: Score,
    ceiling: Score,
    kind: Expected,
) -> (Result<i32, Score>, u64, Score) {
    verdict_on(TWO_CAPTURES, 100, (beta, ceiling), kind)
}

/// What the verification itself returns when `verdict_on` is asked the same question.
fn verified_without((fen, uci): (&str, &str), stored: i16) -> Score {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    search.tunables = asked_from(4);
    let (mut board, held) = position_and_move(fen, uci);
    search.root_depth = 4;
    search.singular(&mut board, 4, 1, held, s_beta_of(stored), Expected::Cut)
}

/// `-TB_WIN_IN_MAX_PLY` is the highest score that counts as a decided loss. One point above it is
/// an ordinary score, so multicut may cut there.
#[test]
fn multicut_refuses_a_table_beta_and_the_decided_edge() {
    for beta in [score::tb_loss_in(4), -score::TB_WIN_IN_MAX_PLY] {
        let (verdict, multicuts, _) = verdict_on_two_captures(beta, INFINITE, Expected::Cut);
        assert_eq!((verdict, multicuts), (Ok(0), 0), "beta {beta}");
    }
    let beta = score::above(-score::TB_WIN_IN_MAX_PLY);
    let (verdict, multicuts, _) = verdict_on_two_captures(beta, INFINITE, Expected::Cut);
    let v = verified_without(TWO_CAPTURES, 100);
    assert_eq!((verdict, multicuts), (Err(v), 1), "beta {beta}");
}

/// A losing tablebase beta lies below the singular beta, where only multicut could act. A winning
/// one lies above it, so this alone shows that the table's move keeps its depth there too.
#[test]
fn a_winning_tablebase_beta_does_not_shorten_the_table_move() {
    let beta = score::tb_win_in(4);
    let (verdict, multicuts, s_beta) = verdict_on_two_captures(beta, INFINITE, Expected::Cut);
    assert!(s_beta < beta, "multicut answers first");
    assert_eq!((verdict, multicuts), (Ok(0), 0));
}

/// The ceiling is the most that the tablebases allow the node. It is given directly here, so that
/// no table files are needed.
#[test]
fn multicut_holds_to_the_ceiling_it_is_given() {
    let (_, _, s_beta) = verdict_on_two_captures(INFINITE, INFINITE, Expected::Cut);
    let (verdict, multicuts, _) =
        verdict_on_two_captures(s_beta, score::below(s_beta), Expected::Cut);
    assert_eq!((verdict, multicuts), (Ok(0), 0));
    let v = verified_without(TWO_CAPTURES, 100);
    for (ceiling, want) in [(s_beta, s_beta), (score::below(v), s_beta), (v, v)] {
        let (verdict, multicuts, _) = verdict_on_two_captures(s_beta, ceiling, Expected::Cut);
        assert_eq!((verdict, multicuts), (Err(want), 1), "ceiling {ceiling}");
    }
}

/// Beta is above the verified score throughout, so that multicut does not end the node first, and
/// the stored score is close enough above it that the other capture still counts as good.
#[test]
fn a_second_good_move_is_a_doubt_only_where_the_node_looks_like_a_cut() {
    let v = verified_without(TWO_CAPTURES, 100);
    let stored = score::raised_by(v, 4);
    let past = score::above(stored);
    let kept = score::to_tt(stored, 1);
    for (kind, beta, want) in [
        (Expected::Cut, stored, -1),
        (Expected::Cut, past, -1),
        (Expected::All, stored, -1),
        (Expected::All, past, 0),
        (Expected::Pv, stored, -1),
        (Expected::Pv, past, 0),
    ] {
        let window = (beta, INFINITE);
        let (verdict, multicuts, s_beta) = verdict_on(TWO_CAPTURES, kept, window, kind);
        assert!(s_beta <= v && v < beta, "another rule answers first");
        assert_eq!((verdict, multicuts), (Ok(want), 0), "{kind:?} under {beta}");
        let window = (beta, score::below(s_beta));
        let (verdict, _, _) = verdict_on(TWO_CAPTURES, kept, window, kind);
        assert_eq!(verdict, Ok(0), "{kind:?} under {beta}, past the ceiling");
    }
}
