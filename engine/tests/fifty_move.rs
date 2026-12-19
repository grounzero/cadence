// SPDX-License-Identifier: GPL-3.0-or-later

//! The fifty-move rule at its boundary, and the table's guard against a stored result that rests on
//! it. The key does not carry the clock, so both are asked of cold and warmed tables.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::{generate_legal, parse_uci};
use cadence_engine::eval;
use cadence_engine::score::{DRAW, INFINITE, Score, mate_in, mated_in};
use cadence_engine::search::{Limits, reverse_futility_margin};
use cadence_engine::tt::Table;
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
            DRAW + 1,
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
            DRAW + 1,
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
                for alpha in [DRAW - 1, DRAW] {
                    let got = ask(&fresh(), fen, depth, alpha, alpha + 1);
                    if (value > alpha) != (got > alpha) {
                        wrong.push(format!(
                            "{name}, depth {depth}, warm {warm}: ({alpha}, {}) returned {got}",
                            alpha + 1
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
    let score = search.node_window(&mut board, depth, 1, beta - 1, beta);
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
    answers_only_below_the_hundredth(0, "reverse futility", QUEEN_UP, 1, |_| DRAW + 1);
    answers_only_below_the_hundredth(1, "the null move", QUEEN_UP, 1, |eval| {
        eval - reverse_futility_margin(HCE, 1) + 1
    });
    answers_only_below_the_hundredth(2, "the capture probe", QUEEN_TO_TAKE, probe, |eval| {
        eval + 200
    });
}

/// The half-move count each recorded call of a traced search stood at, replaying its line from the
/// node searched. A call into quiescence counts one more, for the stand pat or evasion it makes.
#[cfg(debug_assertions)]
fn clocks(fen: &str, calls: &[cadence_engine::search::Call], root_ply: usize) -> Vec<u32> {
    let mut b = support::board(fen);
    let mut line: Vec<cadence_core::Move> = Vec::new();
    let mut out = Vec::with_capacity(calls.len());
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
        out.push(u32::from(b.halfmove_clock()) + u32::from(c.depth == 0));
    }
    out
}

/// Each recorded call that stored a score whose subtree grew the clock by more than the guard's
/// bound for the depth stored, or to the hundredth half-move, named by its ply, depth and clock.
#[cfg(debug_assertions)]
fn overgrown(calls: &[cadence_engine::search::Call], clocks: &[u32]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, c) in calls.iter().enumerate() {
        let Some(stored) = c.stored.filter(|&d| d > 0) else {
            continue;
        };
        let top = calls[i + 1..]
            .iter()
            .zip(&clocks[i + 1..])
            .take_while(|(d, _)| d.ply > c.ply)
            .map(|(_, &k)| k)
            .max()
            .unwrap_or(clocks[i]);
        let grown = top.saturating_sub(clocks[i]);
        if grown > cadence_engine::search::line_plies(u32::from(stored)) || top >= 100 {
            out.push(format!(
                "ply {} depth {} clock {}: stored at {stored}, the clock grew {grown} to {top}",
                c.ply, c.depth, clocks[i]
            ));
        }
    }
    out
}

/// A node that stores a score must have grown the clock below it by no more than the guard allows
/// the depth stored, or a probe at another clock reads a value the fifty-move draw changes. Every
/// stored node is held to it, at clocks from 0 to the guard's edge, and checks by both sides
/// extend a line further than checks by one.
#[cfg(debug_assertions)]
#[test]
fn a_node_stored_at_its_full_depth_searched_no_line_to_the_hundredth_half_move() {
    const DEPTH: u32 = 8;
    let mut wrong = Vec::new();
    for placement in [
        "7k/8/8/8/8/3Q4/8/K7 w",
        "7k/8/8/8/8/8/R7/1R4K1 w",
        "q2k4/8/8/4Q3/8/8/8/K7 w",
        support::MIDDLEGAME
            .split(" - ")
            .next()
            .expect("a placement"),
    ] {
        for clock in [0, 70, 76, 82, 85, 88, 91] {
            let fen = format!("{placement} - - {clock} 60");
            let stop = AtomicBool::new(false);
            let tt = table();
            let mut search = support::search(Limits::depth(DEPTH), &stop, &tt);
            search.trace_calls();
            let _ = search.node_window(&mut position(&fen), DEPTH, 1, -INFINITE, INFINITE);
            let clocks = clocks(&fen, search.calls(), 1);
            for found in overgrown(search.calls(), &clocks).into_iter().take(3) {
                wrong.push(format!("{fen}: {found}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
