// SPDX-License-Identifier: GPL-3.0-or-later

//! The fifty-move rule at its boundary, and the table's guard against a stored result that rests on
//! it. The key does not carry the clock, so both are asked of cold and warmed tables.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_core::{generate_legal, parse_uci};
use cadence_engine::eval;
use cadence_engine::position::{Position, shipped_net};
use cadence_engine::score::{self, DRAW, INFINITE, Score, mate_in, mated_in};
use cadence_engine::search::{Limits, Search, reverse_futility_margin};
use cadence_engine::transposition_table::{Bound, Table};
use cadence_engine::tune::{Tunable, Tunables};
use support::{position, table};

/// The handcrafted set, which every search here reads.
const HCE: &Tunables = &Tunables::HCE;

/// One node at ply one with the window given, on the table given.
fn ask(tt: &Table, fen: &str, depth: u32, alpha: Score, beta: Score) -> Score {
    let stop = AtomicBool::new(false);
    let mut search = support::search(Limits::depth(depth.max(1)), &stop, tt);
    search.node_window(&mut position(fen), depth, 1, alpha, beta)
}

/// The same placement at a zero clock.
fn at_zero(fen: &str) -> String {
    let mut fields: Vec<&str> = fen.split(' ').collect();
    fields[4] = "0";
    fields.join(" ")
}

/// Each position's name and FEN, then its value at ply one, whether that is exact or a lower
/// bound, and the shallowest depth that sees it.
fn boundary() -> [(&'static str, &'static str, Score, bool, u32); 10] {
    [
        (
            "mated at 100",
            "7k/6Q1/6K1/8/8/8/8/8 b - - 100 60",
            mated_in(1),
            true,
            0,
        ),
        (
            "stalemate at 100",
            "7k/5Q2/6K1/8/8/8/8/8 b - - 100 60",
            DRAW,
            true,
            0,
        ),
        (
            "a queen up at 100",
            "7k/8/8/8/8/3Q4/8/K7 w - - 100 60",
            DRAW,
            true,
            0,
        ),
        (
            "mate in one at 99",
            "7k/8/6K1/8/8/8/Q7/8 w - - 99 60",
            mate_in(2),
            true,
            1,
        ),
        (
            "a queen up at 99",
            "7k/8/8/8/8/3Q4/8/K7 w - - 99 60",
            DRAW,
            true,
            0,
        ),
        (
            "a queen down at 99",
            "7k/8/8/8/8/3Q4/8/K7 b - - 99 60",
            DRAW,
            true,
            0,
        ),
        (
            "a queen down at 99 with a good capture first",
            "4r2k/Q7/8/4N3/8/8/8/K7 b - - 99 60",
            DRAW,
            true,
            0,
        ),
        (
            "a queen and a pawn move up at 99",
            "7k/8/8/8/8/3Q4/P7/K7 w - - 99 60",
            score::above(DRAW),
            false,
            0,
        ),
        (
            "a queen to take at 100",
            "3q2k1/5pp1/7p/8/8/8/5PPP/3Q2K1 w - - 100 60",
            DRAW,
            true,
            0,
        ),
        (
            "a queen to take at 99",
            "3q2k1/5pp1/7p/8/8/8/5PPP/3Q2K1 w - - 99 60",
            score::above(DRAW),
            false,
            0,
        ),
    ]
}

/// Each position's value is the game's: mate on the hundredth half-move is mate, any other position
/// there is drawn, and at the ninety-ninth a move that neither mates nor resets the count draws.
/// Asked from depth 0 to one past the capture probe's shallowest, open and null windows about the
/// draw, cold and warmed at clock 0.
#[test]
fn the_fifty_move_boundary_scores_each_position_as_the_game_does() {
    let deepest = HCE.unsigned(Tunable::ProbcutDepth) + 1;
    let mut wrong = Vec::new();
    for (name, fen, value, exact, shallowest) in boundary() {
        for warm in [false, true] {
            for depth in shallowest..=deepest {
                let fresh = || {
                    let tt = table();
                    // A ply deeper than the question from depth 3 up, so a stored result could
                    // answer it.
                    if warm {
                        let _ = ask(&tt, &at_zero(fen), depth.max(3) + 1, -INFINITE, INFINITE);
                    }
                    tt
                };
                if exact {
                    let open = ask(&fresh(), fen, depth, -INFINITE, INFINITE);
                    if open != value {
                        wrong.push(format!("{name}, depth {depth}, warm {warm}: open {open}"));
                    }
                }
                for alpha in [score::below(DRAW), DRAW] {
                    let got = ask(&fresh(), fen, depth, alpha, score::above(alpha));
                    if (value > alpha) != (got > alpha) {
                        wrong.push(format!(
                            "{name}, depth {depth}, warm {warm}: ({alpha}, {}) returned {got}",
                            score::above(alpha)
                        ));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A queen ahead, one move before the question with Black to move, and the reply that reaches it.
/// A position set up from a FEN counts no ply since a null move, which refuses the null move.
const QUEEN_UP: (&str, &str) = ("6k1/8/8/8/8/3Q4/8/K7 b", "g8h8");

/// A queen each with Black's undefended, set up the same way.
const QUEEN_TO_TAKE: (&str, &str) = ("3q3k/5pp1/7p/8/8/8/5PPP/3Q2K1 b", "h8g8");

/// The node `reply` reaches at `clock`, asked at ply one below the beta `bound` reads from its
/// static evaluation. Returns that beta, the answer, and the tries and the cuts of reverse
/// futility, the null move and the capture probe.
fn exits(
    (placement, reply): (&str, &str),
    clock: u32,
    depth: u32,
    bound: fn(Score) -> Score,
) -> (Score, Score, [u64; 3], [u64; 3]) {
    let mut board = position(&format!("{placement} - - {} 60", clock - 1));
    let reply = parse_uci(&generate_legal(&board), reply).expect("a legal reply");
    board.play(reply);
    let beta = bound(eval::evaluate(&board));
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut search = support::search(Limits::depth(depth), &stop, &tt);
    let score = search.node_window(&mut board, depth, 1, score::below(beta), beta);
    let tries = [
        search.reverse_futility_cutoffs(),
        search.null_attempts(),
        search.probcut_attempts(),
    ];
    let cuts = [
        search.reverse_futility_cutoffs(),
        search.null_cutoffs(),
        search.probcut_cutoffs(),
    ];
    (beta, score, tries, cuts)
}

/// The rule at place `rule` of the counts alone cuts its node at a low clock. At the hundredth
/// half-move no rule is tried there and the node is drawn.
fn answers_only_below_the_hundredth(
    rule: usize,
    name: &str,
    node: (&str, &str),
    depth: u32,
    bound: fn(Score) -> Score,
) {
    let (beta, score, _, cuts) = exits(node, 1, depth, bound);
    let mut once = [0; 3];
    once[rule] = 1;
    assert_eq!(
        cuts, once,
        "{name}'s node at a low clock: the rules that cut it"
    );
    assert!(score >= beta, "{name} at a low clock: {score} under {beta}");
    let (_, score, tries, _) = exits(node, 100, depth, bound);
    assert_eq!(score, DRAW, "{name} at the hundredth half-move");
    assert_eq!(
        tries, [0; 3],
        "{name}'s node at the hundredth half-move: a rule was tried"
    );
}

/// Reverse futility, the null move and the capture probe each answer a node before the fifty-move
/// draw is read. Their betas are the least above the draw, a point above what reverse futility
/// returns at, and one only the capture clears.
#[test]
fn no_rule_above_the_draw_answers_at_the_hundredth_half_move() {
    let probe = HCE.unsigned(Tunable::ProbcutDepth);
    answers_only_below_the_hundredth(0, "reverse futility", QUEEN_UP, 1, |_| score::above(DRAW));
    answers_only_below_the_hundredth(1, "the null move", QUEEN_UP, 1, |eval| {
        score::above(score::lowered_by(eval, reverse_futility_margin(HCE, 1)))
    });
    answers_only_below_the_hundredth(2, "the capture probe", QUEEN_TO_TAKE, probe, |eval| {
        score::raised_by(eval, 200)
    });
}

/// The highest half-move count any node of a traced search stood at, by replaying each recorded
/// call's line from the node searched.
#[cfg(debug_assertions)]
fn highest_clock(fen: &str, calls: &[cadence_engine::search::Call], root_ply: usize) -> u8 {
    let mut b = support::board(fen);
    let mut line: Vec<cadence_core::Move> = Vec::new();
    let mut highest = 0;
    for c in calls {
        let below = c.ply - root_ply;
        while line.len() >= below.max(1) {
            let Some(m) = line.pop() else { break };
            if m.is_null() {
                b.unmake_null_move();
            } else {
                b.unmake_move(m);
            }
        }
        if below > 0 {
            if c.moved.is_null() {
                b.make_null_move();
            } else {
                b.make_move(c.moved);
            }
            line.push(c.moved);
        }
        highest = highest.max(b.halfmove_clock());
    }
    highest
}

/// A node whose table entry keeps its full depth must have searched no line to the hundredth
/// half-move, or a later visit at a lower clock reads a draw that is not there. Checks extend a
/// line past its depth, so the queen and the two rooks are asked at clocks up to the guard's edge.
#[cfg(debug_assertions)]
#[test]
fn a_node_stored_at_its_full_depth_searched_no_line_to_the_hundredth_half_move() {
    const DEPTH: u32 = 8;
    let mut wrong = Vec::new();
    for placement in [
        "7k/8/8/8/8/3Q4/8/K7 w",
        "7k/8/8/8/8/8/R7/1R4K1 w",
        support::MIDDLEGAME
            .split(" - ")
            .next()
            .expect("a placement"),
    ] {
        for clock in [70, 76, 82, 85, 88, 91] {
            let fen = format!("{placement} - - {clock} 60");
            let stop = AtomicBool::new(false);
            let tt = table();
            let mut search = support::search(Limits::depth(DEPTH), &stop, &tt);
            search.trace_calls();
            let _ = search.node_window(&mut position(&fen), DEPTH, 1, -INFINITE, INFINITE);
            let root = support::board(&fen);
            let stored = tt.probe(root.key()).expect("the node stored its entry");
            let highest = highest_clock(&fen, search.calls(), 1);
            if u32::from(stored.depth) == DEPTH && highest >= 100 {
                wrong.push(format!(
                    "{fen}: stored at depth {DEPTH}, a line reached half-move {highest}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Kiwipete's placement, side to move, castling and en passant, for a clock to be added.
const KIWIPETE: &str = "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq -";

/// A mate twenty plies off, stored at depth 2, where the clock's guards trust the depth below clock
/// 90: it cuts at clock 79, where it lands by the hundredth half-move, and not at clock 80.
#[test]
fn a_stored_mate_cuts_only_while_the_clock_leaves_it_room() {
    for mate in [mate_in(21), mated_in(21)] {
        for (clock, cuts) in [(79, true), (80, false)] {
            let fen = format!("{KIWIPETE} {clock} 60");
            let tt = table();
            let node = position(&fen);
            let first = generate_legal(&node).as_slice()[0];
            tt.store(node.key(), first, score::to_tt(mate, 1), 2, Bound::Exact);
            let v = ask(&tt, &fen, 2, -INFINITE, INFINITE);
            assert_eq!(v == mate, cuts, "{mate} at clock {clock}: {v}");
        }
    }
}

/// The position scored by the net the build ships.
fn netted(fen: &str) -> Position {
    let net = shipped_net()
        .expect("the shipped net loads")
        .expect("a shipped net");
    Position::with_net(Board::from_fen(fen).expect("a position"), net)
}

/// A depth-2 node at clock 2 takes a mate from its child's deep entry and stores it at its own
/// depth. Read back at clock 89, where it would land past the hundredth half-move, it is no mate.
#[test]
fn a_shallow_parent_cannot_export_a_deep_mate_to_a_late_clock() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut early = netted("7k/8/8/8/2K5/8/8/6R1 b - - 2 120");
    let mut late = netted("7k/8/8/8/2K5/8/8/6R1 b - - 89 120");
    let mut child = early.fork();
    let moves = generate_legal(&child);
    assert_eq!(moves.len(), 1);
    child.make_move(parse_uci(&moves, "h8h7").expect("the only move"));
    let m = parse_uci(&generate_legal(&child), "c4d4").expect("a king move");
    tt.store(
        child.key(),
        m,
        score::to_tt(score::mate_in(15), 2),
        16,
        Bound::Exact,
    );
    let _ = Search::new(&stop, &tt).node(&mut early, 2, 1);
    let v = Search::new(&stop, &tt).node(&mut late, 2, 1);
    assert!(!score::is_mate(v), "mate across the draw boundary: {v}");
}
