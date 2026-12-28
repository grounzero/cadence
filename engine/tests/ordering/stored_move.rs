// SPDX-License-Identifier: GPL-3.0-or-later

//! The move that the transposition table suggests is tried first. It may belong to another
//! position, so it is used only if it is found among the legal moves.

use std::panic::{AssertUnwindSafe, catch_unwind};

use cadence_core::position::Board;
use cadence_core::{Move, Square, generate_legal};
use cadence_engine::position::Position;
use cadence_engine::search::order_first;
use cadence_engine::transposition_table::{self, Bound, Table};

use super::{deep_fens, dense_fens, search_with, table};
use crate::support::{self, board};

/// Shallower than the depth from which a node with no table move is searched less deeply, so the
/// two searches differ only in their table.
const DEEP: u32 = 3;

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

/// The expected list is made by leaving the move out, and not by rotating the list as `order_first`
/// does, so that the test does not repeat the code it checks.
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

/// Two positions can share a table entry, so the stored move may be any 16-bit value, and every one
/// of them is tried.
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

/// A table entry with no move holds `Move::NULL`, which is never a legal move.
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

/// A move from an empty square and a capture on an empty square. No generator makes either, and
/// each makes `make_move` panic.
fn bogus_moves(b: &Board) -> Vec<(Move, &'static str)> {
    let us = b.side_to_move();
    let empty = Square::all().find(|&sq| b.piece_at(sq).is_none());
    let ours = Square::all().find(|&sq| b.piece_at(sq).is_some_and(|p| p.colour() == us));
    let mut out = Vec::new();
    if let (Some(e), Some(o)) = (empty, ours) {
        out.push((
            Move::new_capture(e, o),
            "make_move: no piece on the from square",
        ));
        out.push((Move::new_capture(o, e), "capture: no victim"));
    }
    out
}

/// `make_move` checks for the piece that moves and the piece that is taken in release builds too,
/// so playing a table move unchecked would end the process.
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

/// Stores a move for each of the root's children, which at depth 2 are nearly all the nodes below
/// the root where the main search reads the table. The score is the same in every table, because
/// the quiescence search of the first iteration may use it although its depth is 0.
fn poison(b: &mut Position, tt: &Table, pick: impl Fn(&Board) -> Move) {
    for m in generate_legal(b).iter() {
        b.make_move(m);
        let mv = pick(b);
        tt.store(b.key(), mv, 0, 0, Bound::Upper);
        b.unmake_move(m);
    }
}

/// The last move is chosen because putting it first is a change.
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

/// The two tables differ only in the move they hold, so a different node count can only come from
/// the move. The tests above call `order_first` directly, and this one shows that the search uses
/// the table's move.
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

/// If the search played such a move `make_move` would panic, so the comparison would not be
/// reached.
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

/// The limit is set between measured counts: 3,948 nodes with no table, 3,802 with a table whose
/// move is ignored and 3,670 with the move used.
#[test]
fn the_tables_move_saves_nodes() {
    let fens = deep_fens();
    let (mut with, mut without) = (0u64, 0u64);
    for fen in &fens {
        let (_, _, w) = search_with(
            &mut support::position(fen),
            DEEP,
            &Table::new(transposition_table::DEFAULT_HASH_MB).expect("a table"),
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
