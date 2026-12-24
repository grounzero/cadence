// SPDX-License-Identifier: GPL-3.0-or-later

//! A game is drawn after a hundred half-moves without a capture or a pawn move. The transposition
//! table's key leaves that count out, so these tests also ask with results stored at another count.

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

/// The handcrafted evaluation's parameters, which every search here reads except those of a
/// position that `netted` makes.
const HCE: &Tunables = &Tunables::HCE;

fn ask(tt: &Table, fen: &str, depth: u32, alpha: Score, beta: Score) -> Score {
    let stop = AtomicBool::new(false);
    let mut search = support::search(Limits::depth(depth.max(1)), &stop, tt);
    search.node_window(&mut position(fen), depth, 1, alpha, beta)
}

/// The same position with the half-move count at zero.
fn at_zero(fen: &str) -> String {
    let mut fields: Vec<&str> = fen.split(' ').collect();
    fields[4] = "0";
    fields.join(" ")
}

/// Each row is a name, a FEN, the score at ply one, whether that score is exact or only a lower
/// bound, and the shallowest depth that can find it.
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

/// Mate on the hundredth half-move is still mate, and every other position there is drawn. At the
/// ninety-ninth, a move draws unless it mates, captures or moves a pawn.
#[test]
fn the_fifty_move_boundary_scores_each_position_as_the_game_does() {
    // One past the depth where `ProbCut` starts, so that every rule that can answer a node early is
    // asked.
    let deepest = HCE.unsigned(Tunable::ProbcutDepth) + 1;
    let mut wrong = Vec::new();
    for (name, fen, value, exact, shallowest) in boundary() {
        for warm in [false, true] {
            for depth in shallowest..=deepest {
                let fresh = || {
                    let tt = table();
                    // Stored deeper than the question, so that the table could answer it if nothing
                    // stopped it.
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

/// White is a queen up after Black's reply. The node is reached by a move because the search
/// refuses a null move straight after a FEN is set up.
const QUEEN_UP: (&str, &str) = ("6k1/8/8/8/8/3Q4/8/K7 b", "g8h8");

/// White can take an undefended queen after Black's reply.
const QUEEN_TO_TAKE: (&str, &str) = ("3q3k/5pp1/7p/8/8/8/5PPP/3Q2K1 b", "h8g8");

/// Returns the beta that `bound` chose, the score, and how often reverse futility, the null move
/// and `ProbCut` were tried and how often each cut the node.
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

/// `rule` is the rule's place in the counts that `exits` returns. At a low count only that rule
/// cuts the node, which shows that it would also answer at the hundredth half-move if it were asked
/// there.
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

/// These three rules run before the search checks for the fifty-move draw, so each must leave a
/// drawn node alone by itself. Each beta is chosen so that only one of them can cut the node.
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

/// Replays the recorded calls move by move, to find the highest half-move count that any of their
/// nodes reached.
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

/// A score that rests on the fifty-move draw is wrong when the position comes up again at a lower
/// count, so it must not be stored at a depth where a later search would use it. The queen and the
/// two rooks can keep giving check, and a reply to check in the quiescence search makes a line
/// longer than its depth.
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

/// The Kiwipete position without its last two fields, so that a test can add a half-move count.
const KIWIPETE: &str = "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq -";

/// The stored mate is twenty plies away, so a count of 79 leaves room for it before the hundredth
/// half-move and a count of 80 does not. Its stored depth of 2 passes the check on depth, so only
/// the check on the mate's own distance can refuse it.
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

fn netted(fen: &str) -> Position {
    let net = shipped_net()
        .expect("the shipped net loads")
        .expect("a shipped net");
    Position::with_net(Board::from_fen(fen).expect("a position"), net)
}

/// The first search takes a mate from a deep entry and stores it again at depth 2, which does not
/// show how far away the mate is. At a count of 89 the draw comes first, so the second search must
/// not report the mate.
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
