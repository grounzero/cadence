// SPDX-License-Identifier: GPL-3.0-or-later

//! The table's move put first, what refusing a move is worth, and what the search does with it.

use std::panic::{AssertUnwindSafe, catch_unwind};

use cadence_core::position::Board;
use cadence_core::{Move, Square, generate_legal};
use cadence_engine::position::Position;
use cadence_engine::score::points;
use cadence_engine::search::order_first;
use cadence_engine::tt::{self, Bound, StoredScore, Table};

use super::{deep_fens, dense_fens, search_with, table};
use crate::support::{self, board};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Below any depth at which a missing table move changes a node's depth, so the two arms differ in
/// the table alone.
const DEEP: u32 = 3;

// ---------------------------------------------------------------------------
// `order_first`, on its own
// ---------------------------------------------------------------------------

#[test]
fn the_tables_move_goes_to_the_front() {
    let mut positions = 0;
    let mut moves = 0;
    for fen in support::corpus_fens() {
        let b = board(&fen);
        let legal = generate_legal(&b);
        if legal.is_empty() {
            continue;
        }
        positions += 1;
        for m in legal.iter() {
            let mut list = legal.clone();
            assert!(
                order_first(&mut list, m),
                "{fen}: {m:?} is legal here and was not found"
            );
            assert_eq!(
                list.as_slice()[0],
                m,
                "{fen}: {m:?} was found and is not first"
            );
            assert_eq!(
                list.len(),
                legal.len(),
                "{fen}: the list changed length around {m:?}"
            );
            moves += 1;
        }
    }
    println!("{moves} moves over {positions} positions");
    assert!(positions > 30 && moves > 1000, "{positions}, {moves}");
}

/// Stated as the generated list minus the move, not as a rotation, so the gate is not the
/// implementation written twice.
#[test]
fn the_rest_of_the_list_keeps_its_generated_order() {
    let mut checked = 0;
    for fen in support::corpus_fens() {
        let b = board(&fen);
        let legal = generate_legal(&b);
        let generated: Vec<Move> = legal.iter().collect();
        for m in legal.iter() {
            let mut list = legal.clone();
            assert!(order_first(&mut list, m));
            let rest: Vec<Move> = list.as_slice()[1..].to_vec();
            let without: Vec<Move> = generated.iter().copied().filter(|&x| x != m).collect();
            assert_eq!(rest, without, "{fen}: the order behind {m:?} changed");
            checked += 1;
        }
    }
    assert!(checked > 1000, "{checked}");
}

/// No bit pattern is reserved, so this is every move a collision could produce; only the legal ones
/// are accepted, and the rest leave the list as it was.
#[test]
fn a_move_this_position_does_not_have_is_refused() {
    let mut refused = 0u64;
    let mut accepted = 0u64;
    for fen in dense_fens() {
        let b = board(&fen);
        let legal = generate_legal(&b);
        let generated: Vec<Move> = legal.iter().collect();
        for bits in 0..=u16::MAX {
            let m = Move::from_bits(bits);
            let mut list = legal.clone();
            let found = order_first(&mut list, m);
            if generated.contains(&m) {
                assert!(found, "{fen}: {m:?} is legal and was refused");
                accepted += 1;
            } else {
                assert!(!found, "{fen}: {m:?} is not legal here and was accepted");
                assert_eq!(
                    list.as_slice(),
                    legal.as_slice(),
                    "{fen}: refusing {m:?} changed the list"
                );
                refused += 1;
            }
        }
    }
    println!("{accepted} accepted, {refused} refused");
    assert!(
        accepted > 200,
        "only {accepted} legal patterns were reached"
    );
    assert_eq!(refused + accepted, 65_536 * dense_fens().len() as u64);
}

/// `Move::NULL` is what an empty slot holds, and no generator emits it.
#[test]
fn the_null_move_is_refused_everywhere() {
    for fen in support::corpus_fens() {
        let b = board(&fen);
        let legal = generate_legal(&b);
        let mut list = legal.clone();
        assert!(!order_first(&mut list, Move::NULL), "{fen}");
        assert_eq!(list.as_slice(), legal.as_slice(), "{fen}");
    }
}

// ---------------------------------------------------------------------------
// What refusing is worth: the two panics it stands in front of
// ---------------------------------------------------------------------------

/// The two shapes of bogus move `make_move` does not survive.
fn bogus_moves(b: &Board) -> Vec<(Move, &'static str)> {
    let us = b.side_to_move();
    let empty = Square::all().find(|&sq| b.piece_at(sq).is_none());
    let ours = Square::all().find(|&sq| b.piece_at(sq).is_some_and(|p| p.colour() == us));
    let mut out = Vec::new();
    if let (Some(e), Some(o)) = (empty, ours) {
        // From a square with nothing on it, and on to a square with
        // nothing on it: one panic each, and neither is a move any
        // generator can emit.
        out.push((
            Move::new_capture(e, o),
            "make_move: no piece on the from square",
        ));
        out.push((Move::new_capture(o, e), "capture: no victim"));
    }
    out
}

/// `make_move` reads the mover and victim with `expect`, so in release too an unchecked table move
/// kills the process.
#[test]
fn the_two_bogus_moves_that_would_kill_the_process() {
    let mut checked = 0;
    for fen in support::corpus_fens() {
        let b = board(&fen);
        let legal = generate_legal(&b);
        for (m, expected) in bogus_moves(&b) {
            assert!(
                !legal.contains(m),
                "{fen}: {m:?} was meant to be impossible here"
            );
            let mut list = legal.clone();
            assert!(
                !order_first(&mut list, m),
                "{fen}: {m:?} was accepted into the ordering"
            );

            let mut victim = board(&fen);
            let err = catch_unwind(AssertUnwindSafe(|| victim.make_move(m)))
                .err()
                .unwrap_or_else(|| panic!("{fen}: {m:?} did not panic, so this gate is stale"));
            let msg = err
                .downcast_ref::<String>()
                .map_or_else(String::new, Clone::clone);
            assert!(
                msg.contains(expected),
                "{fen}: {m:?} panicked with {msg:?}, not with {expected:?}"
            );
            checked += 1;
        }
    }
    println!("{checked} bogus moves refused, each of which panics if it is played");
    assert!(checked > 60, "only {checked}");
}

// ---------------------------------------------------------------------------
// The seam: what the search does with a table's move
// ---------------------------------------------------------------------------

/// At depth two the interior nodes are exactly the root's children, so this poisons every key the
/// search can probe; `depth = 0` means the entry is read for its move alone.
fn poison(b: &mut Position, tt: &Table, pick: impl Fn(&Board) -> Move) {
    for m in generate_legal(b).iter() {
        b.make_move(m);
        let mv = pick(b);
        tt.store(b.key(), mv, StoredScore::at(points(0), 0), 0, Bound::Upper);
        b.unmake_move(m);
    }
}

/// The last move `generate_legal` emits here: legal, and last, so that
/// putting it first is a change.
fn last_legal(b: &Board) -> Move {
    generate_legal(b).iter().last().unwrap_or(Move::NULL)
}

fn poisonable() -> Vec<String> {
    support::corpus_fens()
        .into_iter()
        .filter(|f| !generate_legal(&board(f)).is_empty())
        .collect()
}

const POISON_DEPTH: u32 = 2;

/// Against the same table poisoned with `Move::NULL`, so a moved count is the move field's doing
/// alone. An `order_first` never called passes every gate above and fails this.
#[test]
fn the_tables_move_is_read_at_every_interior_node() {
    let fens = poisonable();
    let mut moved = 0;
    for fen in &fens {
        let quiet = table();
        let mut b = support::position(fen);
        poison(&mut b, &quiet, |_| Move::NULL);
        let (_, _, null_nodes) = search_with(&mut b, POISON_DEPTH, &quiet);

        let loud = table();
        let mut b = support::position(fen);
        poison(&mut b, &loud, last_legal);
        let (_, _, loud_nodes) = search_with(&mut b, POISON_DEPTH, &loud);

        if loud_nodes != null_nodes {
            moved += 1;
        }
    }
    println!(
        "{moved} of {} positions changed their node count when the table named a move",
        fens.len()
    );
    assert!(
        moved * 2 > fens.len(),
        "the table's move changed the search in only {moved} of {} positions, \
         so nothing here is testing an ordering",
        fens.len()
    );
}

/// Were the move played, `make_move` would panic and this test would abort rather than report.
#[test]
fn a_move_the_table_cannot_supply_is_ignored_by_the_search() {
    let fens = poisonable();
    let mut checked = 0;
    for fen in &fens {
        let quiet = table();
        let mut b = support::position(fen);
        poison(&mut b, &quiet, |_| Move::NULL);
        let clean = search_with(&mut b, POISON_DEPTH, &quiet);

        for which in 0..2 {
            let poisoned = table();
            let mut b = support::position(fen);
            poison(&mut b, &poisoned, |child| {
                bogus_moves(child)
                    .get(which)
                    .map_or(Move::NULL, |&(m, _)| m)
            });
            let dirty = search_with(&mut b, POISON_DEPTH, &poisoned);
            assert_eq!(
                dirty, clean,
                "{fen}: a bogus table move changed the search (bogus shape {which})"
            );
            checked += 1;
        }
    }
    println!("{checked} poisoned searches, none of them different");
    assert!(checked > 60, "only {checked}");
}

/// Against no table, so it mixes the score's saving with the move's and the sort's: the one gate
/// that fails if `negamax` never reads the move. The bound sits between this tree's 3,670 nodes of
/// 3,948 and the 3,802 it reads when `negamax` passes the move by.
#[test]
fn the_tables_move_saves_nodes() {
    let fens = deep_fens();
    let (mut with, mut without) = (0u64, 0u64);
    for fen in &fens {
        let (_, _, w) = search_with(
            &mut support::position(fen),
            DEEP,
            &Table::new(tt::DEFAULT_HASH_MB).expect("a table"),
        );
        let (_, _, wo) = search_with(
            &mut support::position(fen),
            DEEP,
            &Table::with_buckets(0).expect("a table of no buckets"),
        );
        with += w;
        without += wo;
    }
    println!(
        "depth {DEEP}, {} positions: {without} nodes with no table, {with} with the table \
         and its move",
        fens.len()
    );
    assert!(
        with * 19 < 18 * without,
        "{with} against {without} is what the table was worth before its move was read"
    );
}
