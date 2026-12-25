// SPDX-License-Identifier: GPL-3.0-or-later

//! Late move pruning gives up the quiet moves that come after a certain count in a node's list. A
//! move given up is never looked at again, so its exemptions are tested in the arithmetic, in a
//! real search, or in both.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::{Move, START_FEN, generate_legal};
use cadence_engine::eval::evaluate;
use cadence_engine::picker;
use cadence_engine::position::{Position, shipped_net};
use cadence_engine::score::{
    self, MATE_IN_MAX_PLY, Score, TB_WIN_IN_MAX_PLY, is_decisive, mate_in, mated_in, points,
};
use cadence_engine::search::{
    Limits, REDUCTION_INDEX, Search, futility_margin, lmp_count, lmp_index, lmp_skips,
    lmr_reduction,
};
use cadence_engine::tune::Tunables;
use support::{board, table};

/// The handcrafted evaluation's parameters, because every search but the last scores with that
/// evaluation.
const HCE: &Tunables = &Tunables::HCE;

/// Depth 5 is the first at which every position here gives up a move. Two plies more leave room for
/// the search to change without leaving the test nothing to check.
const GATE_DEPTH: u32 = 7;

// The reduction and futility tests use this position too, so that all three rules are tried on one
// tree.
use support::MIDDLEGAME;

/// Ra8 is a quiet check that mates by force, because White takes each queen that blocks it with
/// check again. It comes so late in the list that the count alone would give it up.
const QUIET_MATE: &str = "6k1/5ppp/8/8/8/8/1qqq4/R5K1 w - - 0 1";

/// Returns the score, then how many nodes the rule admitted, how many moves it gave up and how many
/// it kept because they give check.
fn one_node(fen: &str, depth: u32, alpha: Score) -> (Score, u64, u64, u64) {
    window_node(fen, depth, alpha, score::above(alpha))
}

fn window_node(fen: &str, depth: u32, alpha: Score, beta: Score) -> (Score, u64, u64, u64) {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut b = support::position(fen);
    let mut s = support::search(Limits::depth(depth), &stop, &tt);
    let score = s.node_window(&mut b, depth, 0, alpha, beta);
    (score, s.lmp_nodes(), s.lmp_skipped(), s.lmp_kept_check())
}

/// The same move one place earlier must be kept, which a rule that depended on anything but the
/// count would not do.
#[test]
fn the_count_is_what_gives_the_move_up() {
    let quiet = generate_legal(&board(START_FEN))
        .iter()
        .find(|m| !m.is_noisy())
        .expect("the start position has a quiet move");
    let killers = [Move::NULL; 2];
    for depth in 1..=8 {
        let count = lmp_count(HCE, depth);
        let from = Some(count);
        assert!(
            lmp_skips(from, quiet, killers, count),
            "depth {depth}: the move at the count was searched"
        );
        assert!(
            !lmp_skips(from, quiet, killers, count - 1),
            "depth {depth}: the move one inside the count was given up"
        );
    }
}

/// A move too early in the list to be reduced must not be given up either. Both limits are checked,
/// because the count alone would still pass if the reduction's limit moved.
#[test]
fn nothing_is_deleted_that_the_reduction_will_not_shorten() {
    let quiet = generate_legal(&board(START_FEN))
        .iter()
        .find(|m| !m.is_noisy())
        .expect("the start position has a quiet move");
    for depth in 1..=32 {
        assert!(
            lmp_count(HCE, depth) >= REDUCTION_INDEX,
            "depth {depth}: the count fell inside the reduction's exempt prefix"
        );
        for index in 0..REDUCTION_INDEX {
            assert_eq!(
                lmr_reduction(HCE, depth, index),
                0,
                "depth {depth} index {index}: the reduction fired inside its own prefix"
            );
            assert!(
                !lmp_skips(
                    lmp_index(HCE, false, false, depth, 64, points(0)),
                    quiet,
                    [Move::NULL; 2],
                    index
                ),
                "depth {depth} index {index}: given up inside the reduction's prefix"
            );
        }
    }
}

/// The deeper the search below a node, the more moves it tries before it gives up the rest.
#[test]
fn the_count_is_the_documented_count() {
    assert_eq!(lmp_count(HCE, 1), 3);
    assert_eq!(lmp_count(HCE, 2), 5);
    assert_eq!(lmp_count(HCE, 3), 7);
    assert_eq!(lmp_count(HCE, 4), 11);
    assert_eq!(lmp_count(HCE, 5), 15);
    assert_eq!(lmp_count(HCE, 6), 21);
    assert_eq!(lmp_count(HCE, 7), 27);
    assert_eq!(lmp_count(HCE, 8), 35);
    for depth in 1..64 {
        assert!(
            lmp_count(HCE, depth + 1) > lmp_count(HCE, depth),
            "depth {depth}: the count did not grow"
        );
    }
}

/// The count grows with the depth, so each depth gets one move more than its own count, and only
/// the depth limit can refuse it.
#[test]
fn no_pruning_past_the_depth_limit() {
    let admitted = |depth| {
        let moves = lmp_count(HCE, depth) + 1;
        lmp_index(HCE, false, false, depth, moves, points(0)).is_some()
    };
    assert!(admitted(8), "depth eight");
    for depth in 9..64 {
        assert!(
            !admitted(depth),
            "depth {depth}: the node was admitted past the limit"
        );
    }
}

/// In check every move is a way out of it, so giving one up could miss the only defence to mate.
#[test]
fn a_node_in_check_never_gives_a_move_up() {
    for depth in 0..12 {
        for moves in [1, 8, 40, 256] {
            assert!(
                lmp_index(HCE, true, false, depth, moves, points(0)).is_none(),
                "depth {depth} with {moves} moves"
            );
        }
    }
}

/// A PV node is on the line the search will report, so a move given up there would be missing from
/// the result.
#[test]
fn a_pv_node_never_gives_a_move_up() {
    for depth in 0..12 {
        for moves in [1, 8, 40, 256] {
            assert!(
                lmp_index(HCE, false, true, depth, moves, points(0)).is_none(),
                "depth {depth} with {moves} moves"
            );
        }
    }
}

/// At depth 1 only the root can be admitted, because the only other nodes at that depth are in
/// check. Alpha is far above the evaluation, so that no earlier rule cuts the root.
#[test]
fn the_same_node_is_admitted_at_a_null_window_and_not_at_an_open_one() {
    let (_, null_window, _, _) = one_node(MIDDLEGAME, 1, points(1000));
    assert_eq!(null_window, 1, "the null-window node was not admitted");
    let (_, open_window, skipped, _) = window_node(MIDDLEGAME, 1, points(1000), points(2000));
    assert_eq!(open_window, 0, "the open-window node was admitted");
    assert_eq!(skipped, 0, "the open-window node gave a move up");
}

/// A node with no more moves than the count has nothing to give up, so the rule is switched off for
/// the whole node.
#[test]
fn a_node_inside_the_count_is_not_admitted() {
    for depth in 1..=8 {
        let count = lmp_count(HCE, depth);
        assert!(
            lmp_index(HCE, false, false, depth, count, points(0)).is_none(),
            "depth {depth}: a node of exactly the count was admitted"
        );
        assert!(
            lmp_index(HCE, false, false, depth, count + 1, points(0)).is_some(),
            "depth {depth}: a node one past the count was refused"
        );
    }
}

/// Each check changes one thing about a move that would be given up. The moves come from the
/// generator, so that `is_noisy` is tried on real ones.
#[test]
fn each_exemption_alone_keeps_the_move() {
    let list = generate_legal(&board(START_FEN));
    let quiet = list
        .iter()
        .find(|m| !m.is_noisy())
        .expect("the start position has a quiet move");
    let other = list
        .iter()
        .find(|m| !m.is_noisy() && *m != quiet)
        .expect("the start position has two quiet moves");
    let from = Some(4);
    assert!(
        lmp_skips(from, quiet, [Move::NULL; 2], 8),
        "no exemption in force and no skip"
    );
    assert!(!lmp_skips(None, quiet, [Move::NULL; 2], 8), "the node");
    assert!(
        !lmp_skips(from, quiet, [Move::NULL; 2], 3),
        "inside the count"
    );
    assert!(
        !lmp_skips(from, quiet, [quiet, Move::NULL], 8),
        "the first killer"
    );
    assert!(
        !lmp_skips(from, quiet, [other, quiet], 8),
        "the second killer"
    );
    let noisy = generate_legal(&board(&support::standard_fen("kiwipete")))
        .iter()
        .find(|m| m.is_noisy())
        .expect("Kiwipete has a noisy move");
    assert!(!lmp_skips(from, noisy, [Move::NULL; 2], 8), "noisy");
}

/// Kiwipete has more captures ahead of its quiet moves than the count, so counting them would give
/// up quiet moves that should be searched. Alpha is one point below where futility pruning starts,
/// so that only this rule gives moves up.
#[test]
fn captures_ahead_of_the_quiets_do_not_spend_the_count() {
    let fen = support::standard_fen("kiwipete");
    let b = board(&fen);
    let mut list = generate_legal(&b);
    picker::sort_from(&b, &mut list, 0, [Move::NULL; 2], &picker::Tables::none());
    let count = lmp_count(HCE, 1);
    let ahead = list.iter().take_while(|m| m.is_noisy()).count();
    assert!(
        ahead >= count,
        "{ahead} captures ahead of the quiets, inside the count of {count}"
    );
    let expected = list
        .iter()
        .filter(|m| !m.is_noisy())
        .skip(count)
        .filter(|m| !b.gives_check(*m))
        .count();
    let alpha = score::below(score::raised_by(evaluate(&b), futility_margin(HCE, 1)));
    let (_, nodes, skipped, _) = window_node(&fen, 1, alpha, score::above(alpha));
    assert_eq!(nodes, 1, "the root was not the one node admitted");
    assert_eq!(
        skipped,
        u64::try_from(expected).expect("a move count fits"),
        "the root gave up a quiet inside the quiet count, or kept one past it"
    );
}

/// Both counts are needed, because the rule can admit a node where every late move is exempt and
/// nothing is given up.
#[test]
fn a_middlegame_search_gives_up_late_quiet_moves() {
    for fen in [
        START_FEN.to_string(),
        support::standard_fen("kiwipete"),
        MIDDLEGAME.to_string(),
    ] {
        let stop = AtomicBool::new(false);
        let tt = table();
        let mut b = support::position(&fen);
        let mut s = support::search(Limits::depth(GATE_DEPTH), &stop, &tt);
        let best = s.run(&mut b, &mut Vec::new());
        assert!(!best.is_null(), "{fen}: no move");
        assert_eq!(
            s.completed_depth(),
            GATE_DEPTH,
            "{fen}: the search did not complete depth {GATE_DEPTH}"
        );
        assert!(
            s.lmp_nodes() > 0,
            "{fen}: depth {GATE_DEPTH} searched {} nodes and admitted none",
            s.nodes()
        );
        assert!(
            s.lmp_skipped() > 0,
            "{fen}: {} nodes admitted and not one quiet move given up",
            s.lmp_nodes()
        );
    }
}

/// The mate can only be found by searching a move that the count would give up. No other move need
/// be given up here, because the mate ends the node before any later move is reached.
#[test]
fn a_quiet_check_survives_the_count_and_the_mate_is_found() {
    // The mating move's place is read from the sort and not assumed, so the test cannot pass
    // because the move came early enough to be searched anyway.
    let b = board(QUIET_MATE);
    let mut list = generate_legal(&b);
    picker::sort_from(&b, &mut list, 0, [Move::NULL; 2], &picker::Tables::none());
    let mate = list
        .iter()
        .position(|m| board(QUIET_MATE).gives_check(m) && !m.is_noisy())
        .expect("the gate's own position has a quiet check");
    assert!(
        mate >= lmp_count(HCE, 3),
        "the mating move sorts at {mate}, inside the count of {}",
        lmp_count(HCE, 3)
    );

    let (score, nodes, _, kept) = one_node(QUIET_MATE, 3, points(0));
    assert!(score >= MATE_IN_MAX_PLY, "the mate was not found: {score}");
    assert!(nodes > 0, "the rule admitted no node");
    assert!(
        kept > 0,
        "no move was kept for giving check, so the exemption decided nothing here"
    );
}

/// The count never reaches the first move, and the move loop skips nothing while every move so far
/// loses by force. Either one alone keeps the node from returning the placeholder it started from.
#[test]
fn a_node_that_gives_moves_up_still_has_an_answer() {
    let (score, nodes, skipped, _) = one_node(MIDDLEGAME, 2, points(0));
    assert!(nodes > 0, "the rule admitted no node");
    assert!(skipped > 0, "nothing was given up");
    assert!(
        score > -MATE_IN_MAX_PLY && score < MATE_IN_MAX_PLY,
        "the node returned {score}, which is not a score a move produced"
    );
}

/// When alpha is a decided loss, a quiet move given up may be the only defence to a mate.
#[test]
fn a_node_with_alpha_a_decided_loss_gives_no_move_up() {
    for alpha in [-MATE_IN_MAX_PLY, -TB_WIN_IN_MAX_PLY] {
        for depth in 1..=8 {
            assert!(
                lmp_index(HCE, false, false, depth, 256, alpha).is_none(),
                "depth {depth}, alpha {alpha}"
            );
        }
    }
    assert!(
        lmp_index(HCE, false, false, 1, 256, score::above(-TB_WIN_IN_MAX_PLY)).is_some(),
        "just above the decided loss"
    );
}

/// When alpha is a decided win, giving a move up can only make the node fail low. It cannot report
/// a win that is not there.
#[test]
fn a_node_with_alpha_a_decided_win_gives_moves_up() {
    for alpha in [TB_WIN_IN_MAX_PLY, MATE_IN_MAX_PLY, mate_in(1)] {
        for depth in 1..=8 {
            assert!(
                lmp_index(HCE, false, false, depth, 256, alpha).is_some(),
                "depth {depth}, alpha {alpha}"
            );
        }
    }
}

/// At depth one the root is the only node that can give moves up. The check extension can give a
/// child depth too, but that child is in check, where the rule does not apply.
#[test]
fn a_root_with_alpha_a_decided_win_gives_late_quiet_moves_up() {
    let alpha = TB_WIN_IN_MAX_PLY;
    let (score, nodes, skipped, _) = one_node(MIDDLEGAME, 1, alpha);
    assert_eq!(nodes, 1, "the root was not the one node admitted");
    assert!(skipped > 0, "nothing was given up");
    assert!(
        score <= alpha,
        "the node claimed {score}, a win no move showed"
    );
}

/// When alpha is a decided win the node is asked whether it has a mate, so the quiet check that
/// starts one must still be searched.
#[test]
fn a_quiet_check_survives_the_count_at_a_decided_win_alpha() {
    let (score, nodes, _, kept) = one_node(QUIET_MATE, 3, MATE_IN_MAX_PLY);
    assert!(score > MATE_IN_MAX_PLY, "the mate was not found: {score}");
    assert!(nodes > 0, "the rule admitted no node");
    assert!(
        kept > 0,
        "no move was kept for giving check, so the exemption decided nothing here"
    );
}

/// Black threatens mate in one, and a single White move stops it, which is quiet, gives no check
/// and comes late in the list. A node at depth 1 can report being mated in one only if it gives
/// that move up.
#[test]
fn the_only_defence_against_mate_is_not_given_up() {
    for (fen, defence) in [
        ("8/2k5/8/8/5nq1/8/5PPP/1B1N2K1 w - - 0 1", "d1e3"),
        ("8/3N4/6r1/8/3N2q1/8/5PPP/3k2K1 w - - 0 1", "g2g3"),
        ("8/8/8/8/1B4q1/5b2/3B1PPP/3k2K1 w - - 0 1", "g2g3"),
        ("6k1/2N3q1/8/8/8/5b2/5PPP/5RK1 w - - 0 1", "g2g3"),
        ("3k4/8/8/7N/6n1/8/1q3PPP/1B4KR w - - 0 1", "b1c2"),
        ("5N2/8/8/8/5qn1/1B6/5PPP/2k3KB w - - 0 1", "f2f3"),
        ("8/Bk6/q7/8/7B/8/5PPP/2r2NK1 w - - 0 1", "h2h3"),
        ("8/2N5/B7/1N6/6q1/5b2/3k1PPP/6K1 w - - 0 1", "g2g3"),
    ] {
        let b = board(fen);
        let mut list = generate_legal(&b);
        picker::sort_from(&b, &mut list, 0, [Move::NULL; 2], &picker::Tables::none());
        let at = list
            .iter()
            .position(|m| m.to_uci_chess960() == defence)
            .expect("the defence is legal");
        assert!(
            at >= lmp_count(HCE, 1),
            "{fen}: {defence} sorts at {at}, inside the count"
        );
        let (score, _, _, _) =
            window_node(fen, 1, -MATE_IN_MAX_PLY, score::above(-MATE_IN_MAX_PLY));
        assert!(
            score > mated_in(2),
            "{fen}: mated in one, {defence} given up ({score})"
        );
    }
}

/// Black threatens mate with Qxg2, and White has quiet defences such as Nh4, Ne1 and g3. The node
/// may give quiet moves up, but it must not report a mate that White can avoid.
#[test]
fn a_node_that_gives_moves_up_returns_no_mate_for_a_position_not_lost() {
    let fen = "r3kbnr/p1p2ppp/1pp3q1/4p3/4P3/3P1N1b/PPP2PP1/RNBQ1RK1 w ha - 0 8";
    let net = shipped_net().expect("the shipped net");
    let mut position = Position::scored_by(board(fen), net);
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut search = Search::new(&stop, &tt);
    let got = search.node_window(&mut position, 2, 1, points(47), points(48));
    assert!(!is_decisive(got), "the node returned {got}");
}
