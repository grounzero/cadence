// SPDX-License-Identifier: GPL-3.0-or-later

//! The killers, and what the search does with them.

use std::sync::atomic::AtomicBool;

use cadence_core::{Move, generate_legal};
use cadence_engine::picker::{Tables, sort_from};
use cadence_engine::search::{Limits, order_first, remember_killer};
use cadence_engine::static_exchange::see;
use cadence_engine::transposition_table::Table;

use super::{
    NO_KILLERS, corpus_and_children, deep_fens, late_killers, losing_and_rest, quiets, rank_with,
    sorted, sorted_with,
};
use crate::support::{self, board};

// ---------------------------------------------------------------------------
// The killers, on their own
// ---------------------------------------------------------------------------

/// Three quiet moves is the fewest that leaves one outside both slots.
fn killer_fens() -> Vec<String> {
    support::corpus_fens()
        .into_iter()
        .filter(|fen| quiets(&board(fen)).len() >= 3)
        .collect()
}

/// As two indices: a killer is behind the keeping noisy moves, not all of them, since the losing
/// band sits behind both killers.
#[test]
fn a_killer_is_tried_after_every_keeping_noisy_move_and_ahead_of_every_other_quiet() {
    // Five corpus positions have a losing capture, too few to exercise the narrowing.
    let fens: Vec<String> = corpus_and_children()
        .into_iter()
        .filter(|fen| quiets(&board(fen)).len() >= 3)
        .collect();
    let mut narrowed = 0;
    for fen in &fens {
        let b = board(fen);
        let killers = late_killers(&b);
        let (losing, rest) = losing_and_rest(&b);
        let (_, _, after) = sorted_with(fen, 0, killers);
        let noisy = rest.len();
        assert!(
            after[..noisy].iter().all(|m| m.is_noisy()),
            "{fen}: a killer was ordered in among the noisy moves"
        );
        assert_eq!(
            after[noisy], killers[0],
            "{fen}: the first killer does not head the quiet moves"
        );
        assert_eq!(
            after[noisy + 1],
            killers[1],
            "{fen}: the second killer does not follow the first"
        );
        if !losing.is_empty() {
            narrowed += 1;
        }
    }
    println!(
        "{} positions with three quiet moves or more, {narrowed} of them with a losing capture",
        fens.len()
    );
    assert!(fens.len() > 30, "{}", fens.len());
    assert!(
        narrowed > 5,
        "only {narrowed} positions exercise the narrowing"
    );
}

/// The killers here are always the reverse of generation order, so a single shared rank behind a
/// stable sort fails on every position.
#[test]
fn the_first_killer_is_tried_before_the_second_whatever_their_generation_order() {
    let fens = killer_fens();
    for fen in &fens {
        let b = board(fen);
        let q = quiets(&b);
        let killers = [q[q.len() - 1], q[0]];
        let (_, _, after) = sorted_with(fen, 0, killers);
        let first = after
            .iter()
            .position(|&m| m == killers[0])
            .expect("the first killer is a legal move here");
        let second = after
            .iter()
            .position(|&m| m == killers[1])
            .expect("the second killer is a legal move here");
        assert!(
            first < second,
            "{fen}: the generator emitted {:?} first and the sort kept it there",
            killers[1]
        );
    }
    assert!(fens.len() > 30, "{}", fens.len());
}

/// The noisy moves stay ordered among themselves, the two killers between them and the rest.
#[test]
fn the_list_comes_out_in_descending_rank_order_with_killers() {
    let fens = killer_fens();
    for fen in &fens {
        let b = board(fen);
        let killers = late_killers(&b);
        let (_, _, after) = sorted_with(fen, 0, killers);
        for w in after.windows(2) {
            assert!(
                rank_with(&b, w[0], killers) >= rank_with(&b, w[1], killers),
                "{fen}: {:?} ranks {} and comes before {:?}, which ranks {}",
                w[0],
                rank_with(&b, w[0], killers),
                w[1],
                rank_with(&b, w[1], killers)
            );
        }
    }
    assert!(fens.len() > 30, "{}", fens.len());
}

/// A killer cut at a sibling and may be illegal here; the comparison that finds it in the list is
/// the whole check, so no pseudo-legality checker is needed.
#[test]
fn a_killer_the_position_does_not_have_changes_nothing() {
    let fens = support::corpus_fens();
    let mut checked = 0;
    for (i, fen) in fens.iter().enumerate() {
        let here: Vec<Move> = generate_legal(&board(fen)).iter().collect();
        let donor = board(&fens[(i + 1) % fens.len()]);
        let foreign: Vec<Move> = quiets(&donor)
            .into_iter()
            .filter(|m| !here.contains(m))
            .collect();
        if foreign.len() < 2 {
            continue;
        }
        let (_, _, with) = sorted_with(fen, 0, [foreign[0], foreign[1]]);
        let (_, _, without) = sorted(fen, 0);
        assert_eq!(
            with, without,
            "{fen}: a killer this position does not have moved something"
        );
        checked += 1;
    }
    println!("{checked} positions given two killers of another position");
    assert!(checked > 30, "{checked}");
}

/// Nothing in the signature says a slot holds a quiet move; the picker looks for a killer among the
/// quiet moves alone, and a capture ranked as a killer would sort below every other capture.
#[test]
fn a_noisy_move_named_as_a_killer_keeps_its_noisy_rank() {
    let mut checked = 0;
    for fen in support::corpus_fens() {
        let b = board(&fen);
        let noisy: Vec<Move> = generate_legal(&b).iter().filter(|m| m.is_noisy()).collect();
        if noisy.is_empty() {
            continue;
        }
        let (_, _, with) = sorted_with(&fen, 0, [noisy[noisy.len() - 1], Move::NULL]);
        let (_, _, without) = sorted(&fen, 0);
        assert_eq!(
            with,
            without,
            "{fen}: {:?} was ranked as a killer rather than as a capture",
            noisy[noisy.len() - 1]
        );
        checked += 1;
    }
    println!("{checked} positions with a noisy move to offer");
    assert!(checked > 10, "{checked}");
}

#[test]
fn the_sort_with_killers_is_still_a_permutation() {
    let fens = killer_fens();
    for fen in &fens {
        let b = board(fen);
        let killers = late_killers(&b);
        let (_, generated, after) = sorted_with(fen, 0, killers);
        let mut before: Vec<u16> = generated.iter().map(|m| m.to_bits()).collect();
        let mut sorted_after: Vec<u16> = after.iter().map(|m| m.to_bits()).collect();
        before.sort_unstable();
        sorted_after.sort_unstable();
        assert_eq!(before, sorted_after, "{fen}: the sort changed the move set");
    }
    assert!(fens.len() > 30, "{}", fens.len());
}

/// When the table's move is the killer it stays at the head, unranked, and no second copy appears.
#[test]
fn the_tables_move_stays_in_front_of_a_killer() {
    let (mut apart, mut same) = (0, 0);
    for fen in killer_fens() {
        let b = board(&fen);
        let legal = generate_legal(&b);
        let q = quiets(&b);
        for (tt_move, killer) in [(q[0], q[q.len() - 1]), (q[0], q[0])] {
            let mut list = legal.clone();
            assert!(
                order_first(&mut list, tt_move),
                "{fen}: {tt_move:?} is legal here"
            );
            sort_from(&b, &mut list, 1, [killer, Move::NULL], &Tables::none());
            let after: Vec<Move> = list.iter().collect();
            assert_eq!(after[0], tt_move, "{fen}: the sort moved the table's move");
            let mut bits: Vec<u16> = after.iter().map(|m| m.to_bits()).collect();
            bits.sort_unstable();
            bits.dedup();
            assert_eq!(bits.len(), after.len(), "{fen}: a move was duplicated");
            if tt_move == killer {
                same += 1;
            } else {
                // A losing capture is behind both killers now, so it is part of the tail this index
                // skips.
                let keeping = after[1..]
                    .iter()
                    .filter(|m| m.is_noisy() && see(&b, **m) >= 0)
                    .count();
                assert_eq!(
                    after[1 + keeping],
                    killer,
                    "{fen}: the killer does not head the quiet moves behind the table's move"
                );
                apart += 1;
            }
        }
    }
    println!(
        "{apart} positions with the killer behind the table's move, {same} where they are one move"
    );
    assert!(apart > 30 && same > 30, "{apart} and {same}");
}

// ---------------------------------------------------------------------------
// `remember_killer`, on its own
// ---------------------------------------------------------------------------

/// Three quiet moves and a capture.
fn slots_fixture() -> (Vec<Move>, Vec<Move>) {
    let b = board(&support::standard_fen("kiwipete"));
    let quiet = quiets(&b);
    let noisy: Vec<Move> = generate_legal(&b).iter().filter(|m| m.is_noisy()).collect();
    assert!(
        quiet.len() >= 3 && !noisy.is_empty(),
        "the fixture is not one"
    );
    (quiet, noisy)
}

#[test]
fn a_noisy_move_is_never_remembered_as_a_killer() {
    let mut checked = 0;
    for fen in support::corpus_fens() {
        let b = board(&fen);
        for m in generate_legal(&b).iter().filter(|m| m.is_noisy()) {
            let mut slots = NO_KILLERS;
            remember_killer(&mut slots, m);
            assert_eq!(
                slots, NO_KILLERS,
                "{fen}: {m:?} is noisy and took an empty slot"
            );
            checked += 1;
        }
    }
    let (quiet, noisy) = slots_fixture();
    let full = [quiet[0], quiet[1]];
    for m in &noisy {
        let mut slots = full;
        remember_killer(&mut slots, *m);
        assert_eq!(slots, full, "{m:?} is noisy and displaced a killer");
    }
    println!(
        "{checked} noisy moves offered to empty slots, {} to full ones",
        noisy.len()
    );
    assert!(checked > 40, "{checked}");
}

/// A move already in slot one is promoted rather than duplicated.
#[test]
fn a_new_killer_shifts_the_first_slot_into_the_second() {
    let (quiet, _) = slots_fixture();
    let (a, b, c) = (quiet[0], quiet[1], quiet[2]);

    let mut slots = NO_KILLERS;
    remember_killer(&mut slots, a);
    assert_eq!(slots, [a, Move::NULL], "the first killer takes slot zero");
    remember_killer(&mut slots, b);
    assert_eq!(slots, [b, a], "the second shifts the first back");
    remember_killer(&mut slots, c);
    assert_eq!(slots, [c, b], "the third displaces the oldest");
    remember_killer(&mut slots, b);
    assert_eq!(
        slots,
        [b, c],
        "a move in slot one is promoted, not duplicated"
    );
}

/// The shift would fill both slots with one move.
#[test]
fn remembering_the_first_slot_again_leaves_the_second_alone() {
    let (quiet, _) = slots_fixture();
    let (a, b) = (quiet[0], quiet[1]);
    let mut slots = [a, b];
    remember_killer(&mut slots, a);
    assert_eq!(slots, [a, b], "slot one was overwritten with slot zero");
}

// ---------------------------------------------------------------------------
// The seam: what the search does with the killers
// ---------------------------------------------------------------------------

const REUSE_DEPTH: u32 = 5;

/// `bench` and the UCI layer build a fresh `Search` each time, so nothing reaches this today; it
/// pins that a node count is a function of the code and the table handed in. With no table, the
/// killers are the only state that could carry.
#[test]
fn a_reused_search_remembers_no_killers() {
    let fens = deep_fens();
    let stop = AtomicBool::new(false);
    let mut sink = Vec::new();
    let mut pairs = 0;
    for pair in fens.windows(2) {
        let tt = Table::with_buckets(0).expect("a table of no buckets");
        let mut reused = support::search(Limits::depth(REUSE_DEPTH), &stop, &tt);
        reused.run(&mut support::position(&pair[0]), &mut sink);
        sink.clear();
        let again = reused.run(&mut support::position(&pair[1]), &mut sink);
        let after = reused.nodes();

        let fresh_tt = Table::with_buckets(0).expect("a table of no buckets");
        let mut fresh = support::search(Limits::depth(REUSE_DEPTH), &stop, &fresh_tt);
        sink.clear();
        let alone = fresh.run(&mut support::position(&pair[1]), &mut sink);
        assert_eq!(
            (again, after),
            (alone, fresh.nodes()),
            "{}: the search after another one is not the search on its own",
            pair[1]
        );
        pairs += 1;
    }
    assert!(pairs >= 15, "{pairs}");
}
