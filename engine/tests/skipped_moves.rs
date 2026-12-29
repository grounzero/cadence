// SPDX-License-Identifier: GPL-3.0-or-later

//! Futility pruning and late move pruning both leave quiet moves unsearched. These tests ask for
//! what must hold whichever of the two acts; each has tests of its own in `futility.rs` and
//! `late_move_pruning.rs`.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::{generate_legal, parse_uci};
use cadence_engine::eval::evaluate;
use cadence_engine::score::{self, DRAW};
use cadence_engine::search::{Limits, futility_margin, lmp_count};
use cadence_engine::transposition_table::Bound;
use cadence_engine::tune::Tunables;
use support::{MIDDLEGAME, board, table};

#[derive(Debug, Default, PartialEq, Eq)]
struct Rule {
    nodes: u64,
    skipped: u64,
    kept_for_check: u64,
}

/// Futility pruning comes first, then late move pruning. Alpha is where both can act, and at depth
/// 1 only at this node.
fn counts(fen: &str, table_move: Option<&str>) -> (Rule, Rule) {
    let margin = futility_margin(&Tunables::HCE, 1);
    // Were alpha below a draw, the first move to draw would end the node before either rule was
    // asked about another.
    let alpha = score::raised_by(evaluate(&board(fen)), margin).max(DRAW);
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut node = support::position(fen);
    if let Some(uci) = table_move {
        let m = parse_uci(&generate_legal(&node), uci).expect("a legal move");
        tt.store(node.key(), m, 0, 0, Bound::Lower);
    }
    let mut search = support::search(Limits::depth(1), &stop, &tt);
    let _ = search.node_window(&mut node, 1, 0, alpha, score::above(alpha));
    let futility = Rule {
        nodes: search.futility_nodes(),
        skipped: search.futility_skipped(),
        kept_for_check: search.futility_kept_check(),
    };
    let late = Rule {
        nodes: search.lmp_nodes(),
        skipped: search.lmp_skipped(),
        kept_for_check: search.lmp_kept_check(),
    };
    (futility, late)
}

/// Which rule is asked first changes no search, only which count goes up, so nothing else would
/// notice if the two changed places.
#[test]
fn a_move_that_both_rules_would_skip_is_counted_for_futility_alone() {
    let (futility, late) = counts(MIDDLEGAME, None);
    assert_eq!((futility.nodes, late.nodes), (1, 1), "a rule was off");
    assert_eq!(late.skipped, 0, "late move pruning was asked first");
    // With this many skipped, one of them came late enough for late move pruning to skip it too.
    let late_from = lmp_count(&Tunables::HCE, 1) as u64;
    assert!(futility.skipped > late_from, "no move was in reach of both");
}

/// Qh7 is the only quiet check, and it comes late enough for both rules to reach it. Asking just
/// once whether a move gives check would change one of these counts and no search.
#[test]
fn a_quiet_check_that_both_rules_reach_is_counted_as_kept_by_both() {
    let fen = "2rq1rk1/pb2bpp1/1pn1pn2/8/2BP4/2N1PN2/PPQ2PPP/2R2RK1 w - - 4 14";
    let (futility, late) = counts(fen, None);
    assert_eq!((futility.kept_for_check, late.kept_for_check), (1, 1));
}

/// Taking the queen ends the node. As the table's move it is searched before late move pruning is
/// set up, so only futility pruning counts the node.
#[test]
fn a_node_ended_by_the_stored_move_is_not_counted_for_late_move_pruning() {
    let fen = "3q2k1/5pp1/7p/8/8/8/5PPP/3Q2K1 w - - 0 60";
    let (futility, late) = counts(fen, None);
    assert_eq!((futility.nodes, late.nodes), (1, 1), "a rule was off");
    let (futility, late) = counts(fen, Some("d1d8"));
    assert_eq!((futility.nodes, late.nodes), (1, 0));
}

/// One half-move before the fifty-move draw a quiet move draws, so neither rule may act or count
/// the node as one where it could. One half-move earlier both still act.
#[test]
fn neither_rule_acts_one_half_move_before_the_fifty_move_draw() {
    let at = |clock: u32| {
        let start = MIDDLEGAME.strip_suffix("4 14").expect("the clocks");
        counts(&format!("{start}{clock} 60"), None)
    };
    let (futility, late) = at(98);
    assert_eq!((futility.nodes, late.nodes), (1, 1), "a rule was off");
    assert!(futility.skipped > 0, "no move was skipped");
    assert_eq!(at(99), (Rule::default(), Rule::default()));
}

/// White has one defence against mate. The entry stored for it makes the search ask how the node
/// does without it, and as every other move then loses, each must be tried and not skipped.
#[cfg(debug_assertions)]
#[test]
fn a_search_without_the_only_defence_tries_every_other_move() {
    let mut node = support::netted("8/2k5/8/8/5nq1/8/5PPP/1B1N2K1 w - - 0 1");
    let legal = generate_legal(&node);
    let defence = parse_uci(&legal, "d1e3").expect("a legal knight move");
    let stop = AtomicBool::new(false);
    let tt = table();
    tt.store(node.key(), defence, -5_000, 7, Bound::Lower);
    let mut search = support::search(Limits::depth(8), &stop, &tt);
    search.trace_calls();
    let alpha = score::points(0);
    let _ = search.node_window(&mut node, 8, 1, alpha, score::above(alpha));
    let without = |ply: usize| {
        let calls = search.calls().iter();
        calls.filter(move |c| c.verifying == 1 && c.ply == ply)
    };
    let question = without(1).next().expect("the question was not asked");
    let late = lmp_count(&Tunables::DEFAULT, question.depth);
    assert!(legal.len() > late + 1, "no move is late enough to skip");
    for m in legal.iter() {
        let tried = without(2).any(|c| c.moved == m);
        assert_eq!(tried, m != defence, "{}", m.to_uci_chess960());
    }
}
