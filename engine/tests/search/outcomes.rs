// SPDX-License-Identifier: GPL-3.0-or-later

//! Mates and draws.

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_core::{Move, generate_legal, parse_uci};
use cadence_engine::eval;
use cadence_engine::position::Position;
use cadence_engine::score::{self, DRAW, MATE, mate_in, mated_in, points};
use cadence_engine::search::Limits;

use crate::support::{self, searched as search, table};

fn mv(board: &Board, uci: &str) -> Move {
    parse_uci(&generate_legal(board), uci)
        .unwrap_or_else(|| panic!("{uci} is not legal in {board:?}"))
}

// ---------------------------------------------------------------------------
// Mates
// ---------------------------------------------------------------------------

fn is_mated(b: &Board) -> bool {
    b.in_check() && generate_legal(b).is_empty()
}

fn mates_in_one(b: &mut Position) -> Vec<Move> {
    let mut out = Vec::new();
    for m in generate_legal(b).iter() {
        b.make_move(m);
        if is_mated(b) {
            out.push(m);
        }
        b.unmake_move(m);
    }
    out
}

/// Brute force from `generate_legal` alone, three plies, sharing nothing with the search.
fn mates_in_two(b: &mut Position) -> Vec<Move> {
    let mut out = Vec::new();
    for m in generate_legal(b).iter() {
        b.make_move(m);
        let replies = generate_legal(b);
        let forced = !replies.is_empty()
            && replies.iter().all(|r| {
                b.make_move(r);
                let mated = !mates_in_one(b).is_empty();
                b.unmake_move(r);
                mated
            });
        b.unmake_move(m);
        if forced {
            out.push(m);
        }
    }
    out
}

/// Each key is verified by the brute force above before the engine is asked: a mate in two, and no
/// mate in one.
const MATES_IN_TWO: &[(&str, &str)] = &[
    // Two rooks, the ladder: Rb7+ and Ra8#.
    ("8/7k/R7/8/8/8/8/1R4K1 w - - 0 1", "b1b7"),
    // Queen and king: the quiet Qa7, then Qg7#.
    ("7k/8/5K2/8/8/8/8/Q7 w - - 0 1", "a1a7"),
    // Queen and bishop against a castled king: Qxf7+ Kh8 Qxe8#. Without the rook on e8, Qd8# mates
    // in one through the vacated g8.
    ("4r1k1/5ppp/8/3Q4/2B5/8/8/6K1 w - - 0 1", "d5f7"),
    // The same three, for Black, by mirror.
    ("1r4k1/8/8/8/8/r7/7K/8 b - - 0 1", "b8b2"),
    ("q7/8/8/8/8/5k2/8/7K b - - 0 1", "a8a2"),
    ("6k1/8/8/2b5/3q4/8/5PPP/4R1K1 b - - 0 1", "d4f2"),
];

#[test]
fn the_mate_in_two_positions_are_what_they_claim() {
    for (fen, key) in MATES_IN_TWO {
        let mut b = support::position(fen);
        let key = mv(&b, key);
        assert!(mates_in_one(&mut b).is_empty(), "{fen} has a mate in one");
        let keys = mates_in_two(&mut b);
        assert!(
            keys.contains(&key),
            "{fen}: {key:?} is not a mate in two; these are: {keys:?}"
        );
    }
}

#[test]
fn mate_in_two_is_found_with_the_score_mate_2() {
    for (fen, _) in MATES_IN_TWO {
        let mut b = support::position(fen);
        let keys = mates_in_two(&mut b);
        // Depth 4: mate in two is three plies, and a leaf does not generate the mated side's moves.
        let r = search(&mut b, Limits::depth(4));
        assert!(
            keys.contains(&r.best),
            "{fen}: played {:?}, mates in two are {keys:?}",
            r.best
        );
        assert_eq!(r.score, mate_in(3), "{fen}: score {}", r.score);
        assert_eq!(score::uci(r.score), "mate 2", "{fen}");
        assert_eq!(r.pv.len(), 3, "{fen}: pv {:?}", r.pv);
    }
}

/// Brute force, five plies: every reply leaves a mate in one or two.
fn mates_in_three(b: &mut Position) -> Vec<Move> {
    let mut out = Vec::new();
    for m in generate_legal(b).iter() {
        b.make_move(m);
        let replies = generate_legal(b);
        let forced = !replies.is_empty()
            && replies.iter().all(|r| {
                b.make_move(r);
                let mated = !mates_in_one(b).is_empty() || !mates_in_two(b).is_empty();
                b.unmake_move(r);
                mated
            });
        b.unmake_move(m);
        if forced {
            out.push(m);
        }
    }
    out
}

/// The window opens from depth four around a previous score that is not a mate, so a mate first
/// seen at or past that depth arrives as a fail high through it. Its distance and move must still
/// be exact.
#[test]
fn a_mate_first_found_behind_the_aspiration_window_is_exact() {
    for fen in [
        // Two rooks against a bare king: no iteration scores the mate in three before depth six.
        "R7/8/8/2K5/8/1R6/8/3k4 w - - 0 1",
        // The same material elsewhere on the board, first scored at depth five.
        "5R2/8/8/8/5K2/k7/8/7R w - - 0 1",
    ] {
        let mut b = support::position(fen);
        assert!(mates_in_one(&mut b).is_empty() && mates_in_two(&mut b).is_empty());
        let keys = mates_in_three(&mut b);
        assert!(!keys.is_empty(), "{fen} has no mate in three");
        let stop = AtomicBool::new(false);
        let tt = table();
        let mut sink = Vec::new();
        let mut s = support::search(Limits::depth(8), &stop, &tt);
        let best = s.run(&mut b, &mut sink);
        let roots = s.iteration_roots();
        let first = roots
            .iter()
            .position(|&(_, v)| score::is_mate(v))
            .unwrap_or_else(|| panic!("{fen}: no iteration scored a mate"));
        let depth = first + 1;
        assert!(
            depth >= 4,
            "{fen}: the mate came at depth {depth}, before the window"
        );
        assert!(
            !score::is_mate(roots[first - 1].1),
            "{fen}: depth {} was already a mate",
            depth - 1
        );
        let (found, value) = roots[first];
        assert_eq!(
            value,
            mate_in(5),
            "{fen}: depth {depth} scored {}",
            score::uci(value)
        );
        assert!(
            keys.contains(&found),
            "{fen}: depth {depth} played {found:?}, mates are {keys:?}"
        );
        assert_eq!(
            s.reported_score(),
            mate_in(5),
            "{fen}: final {}",
            score::uci(s.reported_score())
        );
        assert!(
            keys.contains(&best),
            "{fen}: played {best:?}, mates are {keys:?}"
        );
    }
}

#[test]
fn mate_in_one_and_being_mated_in_one_are_scored_by_distance() {
    // Rb8# for White to move; Black to move can only walk into it.
    let mut w = support::position("7k/8/6K1/8/8/8/8/1R6 w - - 0 1");
    let mates = mates_in_one(&mut w);
    assert_eq!(mates, vec![mv(&w, "b1b8")]);
    let r = search(&mut w, Limits::depth(2));
    assert_eq!(r.best, mates[0]);
    assert_eq!(r.score, mate_in(1));
    assert_eq!(score::uci(r.score), "mate 1");

    let mut b = support::position("7k/8/6K1/8/8/8/8/1R6 b - - 0 1");
    assert_eq!(generate_legal(&b).len(), 1, "only Kg8");
    let r = search(&mut b, Limits::depth(3));
    assert_eq!(r.score, mated_in(2), "score {}", r.score);
    assert_eq!(score::uci(r.score), "mate -1");
    // Deeper does not change a forced mate's distance.
    let r = search(&mut b, Limits::depth(5));
    assert_eq!(r.score, mated_in(2), "score {}", r.score);
}

#[test]
fn a_mated_or_stalemated_root_returns_null_with_the_terminal_score() {
    let mut b = support::position("7k/6Q1/6K1/8/8/8/8/8 b - - 0 1");
    assert!(is_mated(&b));
    let r = search(&mut b, Limits::depth(3));
    assert_eq!(r.best, Move::NULL);
    assert_eq!(r.score, mated_in(0));
    assert_eq!(r.score, -MATE);

    let mut b = support::position("7k/8/6Q1/8/8/8/8/7K b - - 0 1");
    assert!(!b.in_check() && generate_legal(&b).is_empty(), "stalemate");
    let r = search(&mut b, Limits::depth(3));
    assert_eq!(r.best, Move::NULL);
    assert_eq!(r.score, DRAW);
}

// ---------------------------------------------------------------------------
// Draws
// ---------------------------------------------------------------------------

/// Black's only save is Qe1+ Kg2, whose position is already twice in the game history. The search
/// must see the threefold two plies in; without the history it sees only the material.
#[test]
fn a_threefold_against_the_game_history_is_a_draw_in_the_tree() {
    // P_b, Black to move, with Qe1 and Kg2 -- then the cycle is played to
    // bring the root back to Qe3 / Kg1 with P_b twice in the history.
    let fen = "7k/RQ4p1/8/8/8/8/5PKP/4q3 b - - 10 40";
    let mut b = support::position(fen);
    for u in ["e1e3", "g2g1", "e3e1", "g1g2", "e1e3", "g2g1"] {
        let m = mv(&b, u);
        b.play(m);
    }
    assert_eq!(b.game_history().len(), 6);
    let root = b.to_fen(cadence_core::FenStyle::Shredder);
    // Kg2 is the only reply to Qe1+: the construction, checked.
    {
        let mut probe = b.duplicate();
        let check = mv(&probe, "e3e1");
        probe.make_move(check);
        let replies = generate_legal(&probe);
        assert_eq!(
            replies.len(),
            1,
            "replies to Qe1+: {:?}",
            replies.as_slice()
        );
        assert_eq!(replies.as_slice()[0], mv(&probe, "g1g2"));
    }
    for depth in 3..=4 {
        let r = search(&mut b, Limits::depth(depth));
        assert_eq!(
            r.best,
            mv(&b, "e3e1"),
            "depth {depth} from {root}: played {:?}",
            r.best
        );
        assert_eq!(r.score, DRAW, "depth {depth}: score {}", r.score);
    }
    // Without the history: the same position is simply lost.
    let mut fresh = support::position(&root);
    let r = search(&mut fresh, Limits::depth(3));
    assert!(r.score < points(-500), "without history, score {}", r.score);
}

/// Whatever Black plays, White's reply reaches a fifty-move draw: neither side has a capture, a
/// pawn move or a mate in one.
#[test]
fn the_fifty_move_rule_is_a_draw_in_the_tree() {
    let fen = "8/8/8/3k4/8/8/8/QQQ1K3 b - - 98 70";
    let mut b = support::position(fen);
    // The construction, checked: after every Black move, White has no mate
    // in one, and neither side has a capture or a pawn move.
    for m in generate_legal(&b).iter() {
        assert!(!m.is_capture());
        b.make_move(m);
        assert!(
            mates_in_one(&mut b).is_empty(),
            "after {m:?} White mates in one"
        );
        b.unmake_move(m);
    }
    let r = search(&mut b, Limits::depth(3));
    assert_eq!(r.score, DRAW, "score {}", r.score);
    // One ply earlier it is a draw too: from the leaf at 99 every move reaches 100 without a mate.
    let mut earlier = support::position("8/8/8/3k4/8/8/8/QQQ1K3 b - - 97 70");
    let r = search(&mut earlier, Limits::depth(2));
    assert_eq!(r.score, DRAW, "score {}", r.score);
    // Two plies earlier the leaf reads 98, short of the draw, so the evaluation stands.
    let mut sooner = support::position("8/8/8/3k4/8/8/8/QQQ1K3 b - - 96 70");
    let r = search(&mut sooner, Limits::depth(2));
    assert!(r.score < points(-1000), "score {}", r.score);
}

/// A stalemate is a draw, and a draw scores below a won position.
#[test]
fn a_stalemate_is_a_draw_and_is_not_chosen_when_winning() {
    // Black's queen on f4; Qf2 would leave White's king on h1, its three
    // squares covered by the queen and the pawns, with no move and not in
    // check.
    let fen = "7k/8/8/8/5q2/6pp/8/7K b - - 0 1";
    let mut b = support::position(fen);
    let qf2 = mv(&b, "f4f2");
    b.make_move(qf2);
    assert!(
        !b.in_check() && generate_legal(&b).is_empty(),
        "Qf2 is not stalemate"
    );
    b.unmake_move(qf2);
    for depth in 2..=4 {
        let r = search(&mut b, Limits::depth(depth));
        assert_ne!(r.best, qf2, "depth {depth} stalemated");
        assert!(r.score > points(500), "depth {depth}: score {}", r.score);
    }
}

/// Quiescence stands pat out of check, so without its own test a stalemate there scores the
/// evaluation, and a cut on it, rather than a draw.
#[test]
fn quiescence_scores_a_stalemate_as_a_draw() {
    let stop = AtomicBool::new(false);
    let tt = table();
    for fen in [
        "k7/2Q5/1K6/8/8/8/8/8 b - - 0 1",
        "7k/8/8/8/8/6pp/5q2/7K w - - 0 1",
    ] {
        let mut b = support::position(fen);
        assert!(
            !b.in_check() && generate_legal(&b).is_empty(),
            "{fen}: not stalemate"
        );
        let mut s = support::search(Limits::default(), &stop, &tt);
        assert_eq!(s.node(&mut b, 0, 1), DRAW, "{fen}: full window");
        let low = score::raised_by(-score::MATE, 1_000);
        let mut s = support::search(Limits::default(), &stop, &tt);
        assert_eq!(
            s.node_window(&mut b, 0, 1, low, score::above(low)),
            DRAW,
            "{fen}: a window below the evaluation"
        );
    }
}

/// A stalemated side far enough ahead passes reverse futility's margin and the null move's, so a
/// main-search node has to find its empty move list before either rule is asked.
#[test]
fn a_stalemate_in_the_main_search_is_a_draw_whatever_the_window() {
    // Black's four rooks are pinned on the diagonals and every other Black piece is blocked; it is
    // reached by a move, so the null move is not refused for following a null.
    let mut b = support::position("KB5B/8/3rpr2/3pkp2/3rpr2/8/4P2B/B7 w - - 0 1");
    let e3 = mv(&b, "e2e3");
    b.make_move(e3);
    assert!(
        !b.in_check() && generate_legal(&b).is_empty(),
        "e3 is not stalemate"
    );
    let ahead = eval::evaluate(&b);
    assert!(
        ahead > points(250),
        "Black is not ahead of the widest window: {ahead}"
    );
    let stop = AtomicBool::new(false);
    for depth in 1..=8 {
        for beta in [1, 100] {
            let tt = table();
            let score = support::search(Limits::default(), &stop, &tt).node_window(
                &mut b,
                depth,
                1,
                points(beta - 1),
                points(beta),
            );
            assert_eq!(score, DRAW, "depth {depth}, window ({}, {beta})", beta - 1);
        }
    }
}

/// No sequence of moves mates in these, so every search of them is a draw however much material
/// the evaluation counts.
#[test]
fn a_position_neither_side_can_win_is_a_draw() {
    for fen in [
        "6k1/8/8/8/8/8/1B6/K7 w - - 0 1",
        "6k1/8/8/8/8/8/1N6/K7 b - - 0 1",
        "6k1/8/8/8/8/8/8/K7 w - - 0 1",
        "6k1/8/8/2b5/8/8/1B6/K7 w - - 0 1",
    ] {
        let mut b = support::position(fen);
        assert!(b.is_insufficient_material(), "{fen}: not a dead position");
        for depth in 1..=4 {
            let r = search(&mut b, Limits::depth(depth));
            assert_eq!(r.score, DRAW, "{fen}: depth {depth}, score {}", r.score);
        }
    }
}

/// The last ply the stack holds scores a position without a move made: mate and stalemate as they
/// are, the fifty-move draw after them, and a quiet position by its evaluation. Quiescence is asked
/// at depth 0 and the main search at depth 1.
#[test]
fn the_last_ply_scores_mate_stalemate_and_the_fifty_move_draw() {
    use cadence_core::MAX_PLY;
    let stop = AtomicBool::new(false);
    for (fen, value) in [
        ("7k/6Q1/6K1/8/8/8/8/8 b - - 0 1", Some(mated_in(MAX_PLY))),
        ("7k/5Q2/6K1/8/8/8/8/8 b - - 0 1", Some(DRAW)),
        ("7k/8/8/8/8/3Q4/8/K7 w - - 100 60", Some(DRAW)),
        ("7k/8/8/8/8/3Q4/8/K7 w - - 0 60", None),
    ] {
        for depth in [0, 1] {
            let tt = table();
            let mut s = support::search(Limits::depth(1), &stop, &tt);
            let got = s.node_window(
                &mut support::position(fen),
                depth,
                MAX_PLY,
                -score::INFINITE,
                score::INFINITE,
            );
            match value {
                Some(v) => assert_eq!(got, v, "{fen} at depth {depth}"),
                None => assert!(
                    got > points(0) && !score::is_decisive(got),
                    "{fen} at depth {depth}: {got}"
                ),
            }
        }
    }
}
