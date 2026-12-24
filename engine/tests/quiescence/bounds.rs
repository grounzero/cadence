// SPDX-License-Identifier: GPL-3.0-or-later

//! Losing captures not searched, and the tree below the horizon bounded.

use cadence_core::{Move, generate_legal, generate_noisy};
use cadence_engine::position::Position;
use cadence_engine::search::Limits;
use cadence_engine::static_exchange::see;

use super::{DEFENDED_BLOCKER, STAND_PAT, best_static_reply, both_colours, fen, root_re_searches};
use crate::support::{self, searched as search};

// ---------------------------------------------------------------------------
// Losing captures are not searched
// ---------------------------------------------------------------------------

// Out of check a noisy move with negative `see` is refused unsearched; in check nothing is, since
// every evasion answers the check. What `see` gets right is `tests/static_exchange.rs`'s gate.

/// Asserted to be the same move and value after every quiet root move; a noisy root move is the
/// main search's business and is skipped.
fn the_only_reply_exchange(b: &mut Position, uci: &str) -> i32 {
    let root = generate_legal(b);
    let mut value = None;
    for m in root.iter().filter(|m| !m.is_noisy()) {
        b.make_move(m);
        let noisy = generate_noisy(b);
        assert_eq!(
            noisy.len(),
            1,
            "{}: after {}, noisy replies {:?}",
            fen(b),
            m.to_uci_chess960(),
            noisy.iter().map(Move::to_uci_chess960).collect::<Vec<_>>()
        );
        let reply = noisy.as_slice()[0];
        assert_eq!(reply.to_uci_chess960(), uci, "{}", fen(b));
        let v = see(b, reply);
        b.unmake_move(m);
        if let Some(prev) = value {
            assert_eq!(
                prev,
                v,
                "{}: the exchange value depends on the root move",
                fen(b)
            );
        }
        value = Some(v);
    }
    value.expect("a quiet root move")
}

/// One node per root move, plus one for each the null window visits twice; a searched capture shows
/// as a node under a leaf, which neither term accounts for.
#[test]
fn a_losing_capture_at_the_horizon_is_refused_without_being_searched() {
    for (fen, reply) in both_colours(STAND_PAT, "f7b3") {
        let mut b = support::position(&fen);
        assert!(the_only_reply_exchange(&mut b, &reply) < 0);
        let expected = best_static_reply(&mut b);
        let roots = generate_legal(&b).len() as u64;
        let re_searched = root_re_searches(&mut b);
        let r = search(&mut b, Limits::depth(1));
        assert_eq!(r.score, expected, "{fen}");
        assert_eq!(
            r.nodes,
            1 + roots + re_searched,
            "{fen}: the losing capture was searched"
        );
    }
}

/// The knight on a3 blocks the pawn, so every root move is a king move and the capture is the same
/// after each.
const WINNING_AT_THE_HORIZON: &str = "7k/5q2/8/8/8/n7/P7/7K w - - 0 1";

#[test]
fn a_winning_capture_at_the_horizon_is_searched() {
    for (fen, reply) in both_colours(WINNING_AT_THE_HORIZON, "f7a2") {
        let mut b = support::position(&fen);
        assert!(the_only_reply_exchange(&mut b, &reply) > 0);
        let ceiling = best_static_reply(&mut b);
        let roots = generate_legal(&b).len() as u64;
        let r = search(&mut b, Limits::depth(1));
        assert!(
            r.nodes > 1 + roots,
            "{fen}: the winning capture was not searched"
        );
        assert!(r.score < ceiling, "{fen}: {} against {ceiling}", r.score);
    }
}

/// `see < 0` is the rule and this is its boundary. The blocked a- and b-pawns keep every quiet root
/// move from changing what defends b3.
const EVEN_AT_THE_HORIZON: &str = "7k/8/8/8/pp6/nP6/P7/7K w - - 0 1";

#[test]
fn an_even_exchange_at_the_horizon_is_searched() {
    for (fen, reply) in both_colours(EVEN_AT_THE_HORIZON, "a4b3") {
        let mut b = support::position(&fen);
        assert_eq!(the_only_reply_exchange(&mut b, &reply), 0);
        let roots = generate_legal(&b).len() as u64;
        let r = search(&mut b, Limits::depth(1));
        assert!(
            r.nodes > 1 + roots,
            "{fen}: the even exchange was not searched"
        );
    }
}

/// The queen capture and the king's recapture under it are searched; a refused evasion is those two
/// nodes missing. The colours differ by null-window re-searches, which follow the order the
/// evasions are tried in, so each count is exact but not one number.
#[test]
fn a_losing_evasion_is_searched_all_the_same() {
    for ((fen, _), expected) in both_colours(DEFENDED_BLOCKER, "a1a1")
        .into_iter()
        .zip([14, 12])
    {
        let mut b = support::position(&fen);
        let r = search(&mut b, Limits::depth(1));
        assert_eq!(r.nodes, expected, "{fen}");
    }
}

/// Between 63,206 nodes with losing captures searched and 10,643 with them refused, a 5.94x window:
/// this rule removes whole subtrees, so a ceiling works here where it failed for the evasion sort.
const CORPUS_DEPTH_TWO_PRUNED_CEILING: u64 = 40_000;

#[test]
fn refusing_losing_captures_saves_nodes() {
    let mut total = 0;
    let mut worst = (0u64, String::new());
    for fen in support::corpus_fens() {
        let mut b = support::position(&fen);
        if generate_legal(&b).is_empty() {
            continue;
        }
        let r = search(&mut b, Limits::depth(2));
        total += r.nodes;
        if r.nodes > worst.0 {
            worst = (r.nodes, fen.clone());
        }
    }
    println!(
        "corpus at depth two, losing captures refused: {total} nodes, worst {} in {}",
        worst.0, worst.1
    );
    assert!(
        total < CORPUS_DEPTH_TWO_PRUNED_CEILING,
        "{total} nodes over the corpus at depth two"
    );
}

// ---------------------------------------------------------------------------
// The tree below the horizon is bounded
// ---------------------------------------------------------------------------

/// Material bounds a horizon that resolves only captures and promotions; one recursing on anything
/// else would not stay under. Measured at 3,019 nodes, Kiwipete the largest, with losing captures
/// refused.
const DEPTH_ONE_NODE_CEILING: u64 = 15_000;

#[test]
fn depth_one_is_bounded_in_every_corpus_position() {
    let mut worst = (0u64, String::new());
    for fen in support::corpus_fens() {
        let mut b = support::position(&fen);
        if generate_legal(&b).is_empty() {
            continue;
        }
        let r = search(&mut b, Limits::depth(1));
        assert_eq!(r.depth, 1, "{fen}");
        assert!(
            r.nodes < DEPTH_ONE_NODE_CEILING,
            "{fen}: {} nodes at depth one",
            r.nodes
        );
        if r.nodes > worst.0 {
            worst = (r.nodes, fen.clone());
        }
    }
    println!("largest depth-one tree: {} nodes in {}", worst.0, worst.1);
}
