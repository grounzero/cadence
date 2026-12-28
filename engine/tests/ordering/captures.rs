// SPDX-License-Identifier: GPL-3.0-or-later

//! How captures are ordered, where the losing ones go, and how many nodes that saves a search.

use cadence_core::{Move, generate_legal, generate_noisy};
use cadence_engine::picker::{Tables, noisy_key, sort_from, sort_noisy};
use cadence_engine::search::order_first;
use cadence_engine::static_exchange::see;
use cadence_engine::transposition_table::Table;

use super::{
    NO_KILLERS, corpus_and_children, deep_fens, dense_fens, late_killers, losing_and_rest,
    losing_capture, quiets, rank, search_with, sorted, sorted_with,
};
use crate::support::{self, board};

/// Each has a noisy move that loses material, one that does not, and three quiet moves, so that one
/// is left besides the two killers.
fn losing_capture_fens() -> Vec<String> {
    corpus_and_children()
        .into_iter()
        .filter(|fen| {
            let b = board(fen);
            let (losing, rest) = losing_and_rest(&b);
            !losing.is_empty() && !rest.is_empty() && quiets(&b).len() >= 3
        })
        .collect()
}

#[test]
fn the_sort_is_a_permutation_of_the_list_it_was_given() {
    let mut checked = 0;
    for fen in support::corpus_fens() {
        let (_, generated, after) = sorted(&fen, 0);
        let mut before: Vec<u16> = generated.iter().map(|m| m.to_bits()).collect();
        let mut sorted_after: Vec<u16> = after.iter().map(|m| m.to_bits()).collect();
        before.sort_unstable();
        sorted_after.sort_unstable();
        assert_eq!(before, sorted_after, "{fen}: the sort changed the move set");
        checked += generated.len();
    }
    println!(
        "{checked} moves over {} positions",
        support::corpus_fens().len()
    );
    assert!(checked > 1000, "{checked}");
}

#[test]
fn the_list_comes_out_in_descending_rank_order() {
    let mut positions = 0;
    for fen in support::corpus_fens() {
        let (b, generated, after) = sorted(&fen, 0);
        if generated.len() < 2 {
            continue;
        }
        for w in after.windows(2) {
            assert!(
                rank(&b, w[0]) >= rank(&b, w[1]),
                "{fen}: {:?} ranks {} and comes before {:?}, which ranks {}",
                w[0],
                rank(&b, w[0]),
                w[1],
                rank(&b, w[1])
            );
        }
        positions += 1;
    }
    assert!(positions > 30, "only {positions} positions had two moves");
}

/// The size of each group is counted before the sort, so a sort that lost a move cannot pass by
/// having a smaller group.
#[test]
fn every_quiet_move_is_tried_between_the_other_noisy_moves_and_the_losing_captures() {
    let (mut mixed, mut losing_behind) = (0, 0);
    for fen in corpus_and_children() {
        let (b, generated, after) = sorted(&fen, 0);
        let last = generated.iter().filter(|&&m| losing_capture(&b, m)).count();
        let noisy = generated.iter().filter(|m| m.is_noisy()).count() - last;
        let quiet = generated.len() - noisy - last;
        assert!(
            after[..noisy]
                .iter()
                .all(|&m| m.is_noisy() && !losing_capture(&b, m)),
            "{fen}: a quiet move or a losing capture is inside the first {noisy}"
        );
        assert!(
            after[noisy..noisy + quiet].iter().all(|m| !m.is_noisy()),
            "{fen}: a noisy move is among the quiet ones"
        );
        assert!(
            after[noisy + quiet..]
                .iter()
                .all(|&m| losing_capture(&b, m)),
            "{fen}: something other than a losing capture is behind the quiet moves"
        );
        if noisy > 0 && quiet > 0 {
            mixed += 1;
        }
        if last > 0 && quiet > 0 {
            losing_behind += 1;
        }
    }
    println!(
        "{mixed} positions had a noisy move and a quiet one, {losing_behind} a losing capture and a quiet one"
    );
    assert!(
        mixed > 10,
        "only {mixed} positions could tell the noisy moves from the quiet ones"
    );
    assert!(
        losing_behind > 50,
        "only {losing_behind} positions could place a losing capture behind a quiet move"
    );
}

/// Quiet moves tie, and so do two captures with the same kind of attacker and of victim if both
/// lose material or neither does. Promotions tie in the same way, where a knight, a bishop and a
/// rook count as one kind.
#[test]
fn moves_of_equal_rank_keep_the_order_they_were_generated_in() {
    let mut ranks = 0;
    for fen in support::corpus_fens() {
        let (b, generated, after) = sorted(&fen, 0);
        let mut seen: Vec<i32> = generated.iter().map(|&m| rank(&b, m)).collect();
        seen.sort_unstable();
        seen.dedup();
        for r in seen {
            let want: Vec<Move> = generated
                .iter()
                .copied()
                .filter(|&m| rank(&b, m) == r)
                .collect();
            let got: Vec<Move> = after
                .iter()
                .copied()
                .filter(|&m| rank(&b, m) == r)
                .collect();
            assert_eq!(got, want, "{fen}: rank {r} was reordered within itself");
            ranks += 1;
        }
    }
    assert!(ranks > 60, "only {ranks} rank classes");
}

#[test]
fn the_sort_leaves_the_head_of_the_list_alone() {
    let mut checked = 0;
    for fen in dense_fens() {
        let b = board(&fen);
        let generated: Vec<Move> = generate_legal(&b).iter().collect();
        for start in 0..=generated.len() {
            let mut list = generate_legal(&b);
            sort_from(&b, &mut list, start, NO_KILLERS, &Tables::none());
            let after: Vec<Move> = list.iter().collect();
            assert_eq!(
                after[..start],
                generated[..start],
                "{fen}: sorting from {start} moved something in front of it"
            );
            for w in after[start..].windows(2) {
                assert!(
                    rank(&b, w[0]) >= rank(&b, w[1]),
                    "{fen}: sorting from {start} left the tail out of order"
                );
            }
            checked += 1;
        }
    }
    println!("{checked} (position, start) pairs");
    assert!(checked > 100, "{checked}");
}

/// The table's move must stay first whatever it is, even a quiet move ahead of the capture of a
/// queen.
#[test]
fn the_tables_move_stays_in_front_of_the_sort() {
    let mut quiet_in_front = 0;
    for fen in support::corpus_fens() {
        let b = board(&fen);
        let legal = generate_legal(&b);
        for m in legal.iter() {
            let mut list = legal.clone();
            assert!(order_first(&mut list, m), "{fen}: {m:?} is legal here");
            sort_from(&b, &mut list, 1, NO_KILLERS, &Tables::none());
            let after: Vec<Move> = list.iter().collect();
            assert_eq!(after[0], m, "{fen}: the sort moved the table's move");
            for w in after[1..].windows(2) {
                assert!(
                    rank(&b, w[0]) >= rank(&b, w[1]),
                    "{fen}: the tail behind {m:?} is out of order"
                );
            }
            if !m.is_noisy() && after[1..].iter().any(|m| m.is_noisy()) {
                quiet_in_front += 1;
            }
        }
    }
    println!("{quiet_in_front} quiet table moves kept ahead of a noisy one");
    assert!(
        quiet_in_front > 150,
        "only {quiet_in_front} cases where the stage order was observable"
    );
}

// A losing capture is tried after every quiet move, and a losing promotion right after the killers.
// Where the losing captures go, which captures count as losing, and their order among themselves
// are each tested below.

#[test]
fn a_losing_capture_is_tried_after_every_quiet_move() {
    let fens = losing_capture_fens();
    let mut with_capture = 0;
    for fen in &fens {
        let b = board(fen);
        let killers = late_killers(&b);
        let (losing, rest) = losing_and_rest(&b);
        let promotions = losing.iter().filter(|&&m| !losing_capture(&b, m)).count();
        let captures = losing.len() - promotions;
        let (_, _, after) = sorted_with(fen, 0, killers);
        // [ the noisy moves that do not lose ][ killer 0 ][ killer 1 ]
        // [ the promotions that lose ][ every other quiet move ][ the captures that lose ]
        let n = rest.len();
        assert!(
            after[..n].iter().all(|m| m.is_noisy() && see(&b, *m) >= 0),
            "{fen}: the first {n} are not the noisy moves that keep material"
        );
        assert_eq!(after[n], killers[0], "{fen}: the first killer is misplaced");
        assert_eq!(
            after[n + 1],
            killers[1],
            "{fen}: the second killer is misplaced"
        );
        let band = &after[n + 2..n + 2 + promotions];
        assert!(
            band.iter().all(|&m| m.is_noisy() && !losing_capture(&b, m)),
            "{fen}: the band behind the killers is not the losing promotions"
        );
        let tail = after.len() - captures;
        assert!(
            after[n + 2 + promotions..tail]
                .iter()
                .all(|m| !m.is_noisy()),
            "{fen}: a noisy move sits in the quiet block"
        );
        assert!(
            after[tail..].iter().all(|&m| losing_capture(&b, m)),
            "{fen}: the tail behind the quiet block is not the losing captures"
        );
        if captures > 0 {
            with_capture += 1;
        }
    }
    println!(
        "{} positions with a losing noisy move, a keeping one and three quiet moves, {with_capture} with a losing capture",
        fens.len()
    );
    assert!(fens.len() > 50, "only {} positions", fens.len());
    assert!(
        with_capture > 50,
        "only {with_capture} positions with a losing capture"
    );
}

/// A losing capture may have the better victim or the cheaper attacker, and an order that looked
/// only at those would then try it first. `inverted` counts those pairs, because only they can tell
/// the two rules apart.
#[test]
fn the_band_is_decided_by_the_exchange_and_not_by_the_victim() {
    let mut inverted = 0;
    for fen in losing_capture_fens() {
        let b = board(&fen);
        let (losing, rest) = losing_and_rest(&b);
        let (_, _, after) = sorted_with(&fen, 0, NO_KILLERS);
        let pos = |m: Move| after.iter().position(|&x| x == m).expect("in the list");
        for &l in &losing {
            for &r in &rest {
                assert!(
                    pos(r) < pos(l),
                    "{fen}: {} loses material and is tried before {}",
                    l.to_uci_chess960(),
                    r.to_uci_chess960()
                );
                if noisy_key(&b, l) > noisy_key(&b, r) {
                    inverted += 1;
                }
            }
        }
    }
    println!("{inverted} pairs where the losing capture has the better victim");
    assert!(
        inverted > 90,
        "only {inverted} pairs could tell the exchange from the victim"
    );
}

/// Giving every losing capture the same rank would lose the order among them: the most valuable
/// victim first, and then the least valuable attacker.
#[test]
fn the_losing_captures_keep_their_order_among_themselves() {
    let mut checked = 0;
    for fen in losing_capture_fens() {
        let b = board(&fen);
        let (_, _, after) = sorted_with(&fen, 0, NO_KILLERS);
        let got: Vec<Move> = after
            .into_iter()
            .filter(|&m| losing_capture(&b, m))
            .collect();
        let mut want = got.clone();
        want.sort_by_key(|&m| -noisy_key(&b, m));
        assert_eq!(
            got, want,
            "{fen}: the losing captures are not in MVV-LVA order among themselves"
        );
        if got.len() > 1 {
            checked += 1;
        }
    }
    println!("{checked} positions with two losing captures or more");
    assert!(checked > 40, "only {checked} positions could tell");
}

#[test]
fn the_quiescence_searchs_noisy_sort_does_not_demote() {
    let mut mixed = 0;
    for fen in losing_capture_fens() {
        let b = board(&fen);
        if b.in_check() {
            continue;
        }
        let mut list = generate_noisy(&b);
        sort_noisy(&b, &mut list);
        let after: Vec<Move> = list.iter().collect();
        for w in after.windows(2) {
            assert!(
                noisy_key(&b, w[0]) >= noisy_key(&b, w[1]),
                "{fen}: the noisy sort is not in victim order"
            );
        }
        if after.iter().any(|&m| see(&b, m) < 0) && after.iter().any(|&m| see(&b, m) >= 0) {
            mixed += 1;
        }
    }
    println!("{mixed} out-of-check positions with both kinds of noisy move");
    assert!(mixed > 50, "only {mixed} positions could tell");
}

/// With the handcrafted evaluation's margin of 0 the quiescence search skips every noisy move that
/// loses material, so the moves it does search come in the same order either way. That is why
/// `sort_noisy` works out no exchanges.
#[test]
fn demoting_the_moves_the_quiescence_search_refuses_would_reorder_nothing() {
    let mut compared = 0;
    for fen in corpus_and_children() {
        let b = board(&fen);
        if b.in_check() {
            continue;
        }
        let mut plain = generate_noisy(&b);
        sort_noisy(&b, &mut plain);
        let mut demoted = generate_noisy(&b);
        sort_from(&b, &mut demoted, 0, NO_KILLERS, &Tables::none());
        let searched = |l: &cadence_core::MoveList| -> Vec<Move> {
            l.iter().filter(|&m| see(&b, m) >= 0).collect()
        };
        assert_eq!(
            searched(&plain),
            searched(&demoted),
            "{fen}: the moves the quiescence search would try come out in a different order"
        );
        if plain.iter().any(|m| see(&b, m) < 0) {
            compared += 1;
        }
    }
    println!("{compared} out-of-check positions with a move the search would refuse");
    assert!(compared > 50, "only {compared} positions could tell");
}

/// Depth 6 is deep enough to show the saving.
const SORT_DEPTH: u32 = 6;

/// With no table there is no table move to put first, so any saving comes from the captures' order,
/// the killers and the histories together. The count it is compared with was measured with no
/// ordering at all, and must be measured again when pruning changes, which can lower it too.
#[test]
fn the_capture_sort_saves_nodes() {
    let fens = deep_fens();
    let mut total = 0u64;
    for fen in &fens {
        let (_, _, n) = search_with(
            &mut support::position(fen),
            SORT_DEPTH,
            &Table::with_buckets(0).expect("a table of no buckets"),
        );
        total += n;
    }
    println!(
        "depth {SORT_DEPTH}, {} positions, no table: {total} nodes",
        fens.len()
    );
    assert!(
        total * 10 < 9 * 1_281_421,
        "{total} nodes against the 1,281,421 the same search took with no ordering at all"
    );
}
