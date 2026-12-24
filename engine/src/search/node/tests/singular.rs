// SPDX-License-Identifier: GPL-3.0-or-later

//! The extension count and the singular question, read from the call record.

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

/// The frozen set asking from a net's shallowest depth.
fn asking() -> Tunables {
    asked_from(Tunables::DEFAULT.get(Tunable::SingularDepth))
}

/// A queen's checks on a king with a rook beside it, so the bound on checks from far ahead extends
/// them all.
const CHECKS: &str = "6k1/8/8/8/3q4/8/5PPP/6KR w - - 0 1";

/// The checking children of a node at ply one under a planted count, at a root depth of four.
/// Under a high window every move is searched, and a check is neither reduced nor skipped.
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

/// One ply short of the cap a check is extended and its count reaches the root depth; at the
/// cap it is searched one ply down and the count stays.
#[test]
fn a_line_at_its_cap_takes_no_check_extension() {
    for c in checking_children(3) {
        assert_eq!((c.depth, c.extensions), (3, 4), "below the cap: {c:?}");
    }
    for c in checking_children(4) {
        assert_eq!((c.depth, c.extensions), (2, 4), "at the cap: {c:?}");
    }
}

/// Over a stale count at its ply, the null move's child takes its parent's.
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

/// Over a stale count at its ply, the capture probe's child takes its parent's.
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

/// A count left at every ply by an earlier run: the gates' entry starts the line at none, so no
/// call holds more than its ply, which is all the handcrafted search's uncapped count allows.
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

/// A back-rank mate in one, a queen hanging to a pawn, the same giving check, and the queen
/// hanging to two pawns.
const BACK_RANK: &str = "6k1/5ppp/8/8/8/8/8/R5K1 w - - 0 1";
const QUEEN_HANGS: &str = "4k3/8/8/3q4/4P3/8/8/4K3 w - - 0 1";
const QUEEN_HANGS_CHECKING: &str = "8/8/2k5/3q4/4P3/8/8/4K3 w - - 0 1";
const QUEEN_HANGS_TWICE: &str = "4k3/8/8/3q4/2P1P3/8/8/4K3 w - - 0 1";

fn position_and_move(fen: &str, uci: &str) -> (Position, Move) {
    let root = Board::from_fen(fen).expect("a position");
    let m = parse_uci(&generate_legal(&root), uci).expect("a legal move");
    (Position::new(root), m)
}

/// The mate left out: no call below the verification makes it and its value is undecided,
/// where the same node searched plainly at the verification's depth finds it.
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

/// An exact entry at the verification's depth, which would answer it at once: the verification
/// neither reads it nor overwrites it.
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

/// The middlegame after h2h3, black to move at ply one, searched with its own evaluation offset
/// to make the window: as a verification at `depth`, or plainly at the verification's depth.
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

/// At depths where no node below the excluded one can take them, its own null move, capture
/// probe and iterative reduction are each counted at zero, where the plain node takes each.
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

/// An entry that would admit a node at the excluded node's depth: no verification runs inside
/// the one called.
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

/// The evaluation the node wrote survives its verification, and its slot is empty after; the
/// gates' entry clears an exclusion an earlier run left.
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

/// A check or a singular table move takes one ply and the two together take one; at the cap
/// neither takes any, and only a singular move without a check is counted.
#[test]
fn a_singular_move_takes_one_ply_however_it_is_granted() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = Search::new(&stop, &tt);
    search.tunables = asking();
    search.root_depth = 8;
    let board = Board::from_fen(MIDDLEGAME).expect("the middlegame");
    for (check, singular, want) in [
        (false, false, 0),
        (true, false, 1),
        (false, true, 1),
        (true, true, 1),
    ] {
        search.extensions[3] = 2;
        assert_eq!(
            search.extend(&board, check, singular, 3),
            want,
            "{check} {singular}"
        );
        assert_eq!(search.extensions[4], 2 + want.unsigned_abs());
        search.extensions[3] = 8;
        assert_eq!(
            search.extend(&board, check, singular, 3),
            0,
            "at the cap: {check} {singular}"
        );
    }
    assert_eq!(search.stats.singular_extensions.get(), 1);
}

/// Under the handcrafted set an admitted entry is asked nothing and a check at the cap is still
/// extended, as `0.6.0` searched.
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
    assert_eq!(search.extend(&board, true, false, 3), 1);
}

/// The bound on checks from far ahead refuses the check and not the singular move: a queen's check
/// on a bare king takes its ply only where the move is singular.
#[test]
fn a_singular_check_from_far_ahead_still_takes_its_ply() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = Search::new(&stop, &tt);
    search.tunables = asking();
    search.root_depth = 8;
    let board = Board::from_fen("k7/8/8/8/8/8/8/Q6K b - - 0 1").expect("a queen's check");
    assert!(board.in_check(), "no check to extend");
    for (singular, want) in [(false, 0), (true, 1)] {
        search.extensions[3] = 2;
        assert_eq!(search.extend(&board, true, singular, 3), want, "{singular}");
    }
    assert_eq!(search.stats.singular_extensions.get(), 1);
}

/// The frozen set asking from `depth`, so a retune of a net's margins moves none of these gates.
fn asked_from(depth: i32) -> Tunables {
    let mut tunables = Tunables::HCE;
    let param = &PARAMS[Tunable::SingularDepth as usize];
    param.set(&mut tunables, depth);
    tunables
}

/// What a node at ply one showed with the capture e4d5 as its table's move: the calls one ply
/// below it, the move, the verifications and cuts, its value, and whether its entry changed.
struct Below {
    calls: Vec<Call>,
    table_move: Move,
    tests: u64,
    value: Score,
    multicuts: u64,
    stored: bool,
}

/// `tunables` decides the depth asked from, and `window` the node's.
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

/// Admitted, the capture is the one move that holds, and its child keeps the node's depth
/// while no other move is extended; an upper bound admits nothing and the capture is searched a
/// ply down. The verification searches its first move at both depths, since no rule gives a move
/// up before one has been searched.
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

/// Far above the node's value, so no move cuts and every one is searched.
const HIGH_WINDOW: (Score, Score) = (HIGH, score::above(HIGH));

/// The capture gives check as well as being singular, and takes one ply, not two.
#[test]
fn a_singular_table_move_that_checks_is_extended_once() {
    let lower = (Bound::Lower, 500);
    let found = below_a_table_move(QUEEN_HANGS_CHECKING, lower, 8, asking(), HIGH_WINDOW);
    assert_eq!(found.tests, 1);
    assert_eq!(depths_of(&found.calls, found.table_move), [8]);
}

/// Either pawn takes the queen, so the search without the table's capture still holds its
/// score: asked, the capture is not singular and is searched a ply down.
#[test]
fn two_moves_that_hold_extend_neither() {
    let lower = (Bound::Lower, 100);
    let found = below_a_table_move(QUEEN_HANGS_TWICE, lower, 4, asked_from(4), HIGH_WINDOW);
    assert_eq!((found.tests, found.multicuts), (1, 0));
    assert_eq!(depths_of(&found.calls, found.table_move), [3]);
}

/// The same, under a beta at the singular beta: the other capture beats it, so two moves do and
/// the node returns the singular beta, searching nothing outside the verification and storing
/// nothing. Shallower than the capture probe, which would cut first.
#[test]
fn two_moves_beating_beta_return_the_singular_beta_unstored() {
    let s_beta = singular_beta(
        score::from_tt(100, 1),
        4,
        Tunables::HCE.get(Tunable::SingularMargin),
    );
    let lower = (Bound::Lower, 100);
    let window = (score::below(s_beta), s_beta);
    let found = below_a_table_move(QUEEN_HANGS_TWICE, lower, 4, asked_from(4), window);
    assert_eq!((found.tests, found.multicuts), (1, 1));
    assert_eq!(found.value, s_beta);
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

/// A stop at the verification's first move, deep enough that it searches one: the node returns
/// the aborted value, stores nothing over the entry that admitted it, and leaves no exclusion.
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

    // Asked alone across the same stop, the verdict is the stop and never singular.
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

/// The left-out move is the only legal one, or the only one that escapes mate in one, and the node
/// clears the reverse futility margin by far: the verification still searches, and nothing holds.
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

/// The two captures of `two_moves_beating_beta_return_the_singular_beta_unstored`, under a beta at
/// a mate: the verification holds, and no cut is taken on a decided beta.
#[test]
fn multicut_refuses_a_decided_beta() {
    let beta = score::mated_in(20);
    let window = (score::below(beta), beta);
    let lower = (Bound::Lower, 100);
    let found = below_a_table_move(QUEEN_HANGS_TWICE, lower, 4, asked_from(4), window);
    assert_eq!((found.tests, found.multicuts), (1, 0));
}

/// Queen checks answered by forced king moves, each answer stored as a table move and so singular:
/// no line below the node runs past `line_plies` of its depth. The handcrafted set is the control.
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

/// At a shallowest depth of one or two the verification still searches a ply, so the entry that
/// raised the question cannot answer it: the capture alone holds, and nothing cuts.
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

/// A guard, passing before the fixes too: with the singular beta above beta, the node returns the
/// singular beta itself, a lower bound past beta, and stores nothing.
#[test]
fn a_singular_beta_above_beta_is_returned_whole() {
    let margin = Tunables::HCE.get(Tunable::SingularMargin);
    let s_beta = singular_beta(score::from_tt(100, 1), 4, margin);
    let beta = score::lowered_by(s_beta, 50);
    let lower = (Bound::Lower, 100);
    let window = (score::below(beta), beta);
    let found = below_a_table_move(QUEEN_HANGS_TWICE, lower, 4, asked_from(4), window);
    assert_eq!((found.tests, found.multicuts), (1, 1));
    assert_eq!(found.value, s_beta);
    assert!(!found.stored, "the node stored over the entry");
}

/// A guard, passing before the fixes too: a stop inside a verification whose singular beta lies
/// under the aborted value is the verdict, never a cut.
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

/// A guard, passing before the fixes too: the correction rule learns a usable result at a plain
/// node and refuses the same at the excluded node, and real verifications one ply deep learn none.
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
    // The control: an exact result off the evaluation, with a quiet best move, is learned.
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

/// A guard, passing before the fixes too: with the mate left out at ply one, the same position
/// searched at ply three plays it and finds the mate.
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

/// A node the internal iterative reduction shortens holds the extensions below it to the depth it
/// stores at, not the depth it was entered at.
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

/// The verdict on the two captures of `two_moves_beating_beta_return_the_singular_beta_unstored`,
/// asked directly so that no margin rule answers first, with its multicuts and singular beta.
fn verdict_on_two_captures(beta: Score, ceiling: Score) -> (Result<bool, Score>, u64, Score) {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    search.tunables = asked_from(4);
    let (mut board, capture) = position_and_move(QUEEN_HANGS_TWICE, "e4d5");
    let key = board.key();
    tt.store(key, capture, 100, 3, Bound::Lower);
    search.root_depth = 4;
    let hit = tt.probe(key);
    let verdict = search.singular_verdict(&mut board, hit, 4, 1, Expected::Cut, (beta, ceiling));
    let margin = Tunables::HCE.get(Tunable::SingularMargin);
    let s_beta = singular_beta(score::from_tt(100, 1), 4, margin);
    (verdict, search.stats.multicut_cutoffs.get(), s_beta)
}

/// A table's loss as beta, and beta at the decided scale's edge, are refused as a mate is; a point
/// above the edge is an ordinary beta, which multicut cuts.
#[test]
fn multicut_refuses_a_table_beta_and_the_decided_edge() {
    for beta in [score::tb_loss_in(4), -score::TB_WIN_IN_MAX_PLY] {
        let (verdict, multicuts, _) = verdict_on_two_captures(beta, INFINITE);
        assert_eq!((verdict, multicuts), (Ok(false), 0), "beta {beta}");
    }
    let beta = score::above(-score::TB_WIN_IN_MAX_PLY);
    let (verdict, multicuts, s_beta) = verdict_on_two_captures(beta, INFINITE);
    assert_eq!((verdict, multicuts), (Err(s_beta), 1), "beta {beta}");
}

/// The ceiling rule without the tables: a ceiling a point under the singular beta refuses the cut,
/// and one at the singular beta allows it.
#[test]
fn multicut_holds_to_the_ceiling_it_is_given() {
    let (_, _, s_beta) = verdict_on_two_captures(INFINITE, INFINITE);
    let (verdict, multicuts, _) = verdict_on_two_captures(s_beta, score::below(s_beta));
    assert_eq!((verdict, multicuts), (Ok(false), 0));
    let (verdict, multicuts, _) = verdict_on_two_captures(s_beta, s_beta);
    assert_eq!((verdict, multicuts), (Err(s_beta), 1));
}
