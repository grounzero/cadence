// SPDX-License-Identifier: GPL-3.0-or-later

//! What the table does to a search, and that asking for a bucket early (the prefetch) changes no
//! answer.

use std::sync::atomic::AtomicBool;

use cadence_core::generate_legal;
use cadence_core::position::Board;
use cadence_engine::position::Position;
use cadence_engine::score::{INFINITE, Score, mate_in, mated_in, points};
use cadence_engine::search::{Limits, Search};
use cadence_engine::transposition_table::{self, Bound, Table};

use super::{no_table, search_with, table};
use crate::support::{self, Rng};

/// With no table no node has a stored move, and the reduction for that would shorten every one it
/// applies to. So it is set to zero on both sides.
fn nodes_without_iir(board: &mut Position, depth: u32, tt: &Table) -> u64 {
    let stop = AtomicBool::new(false);
    let mut s = support::search(Limits::depth(depth), &stop, tt);
    s.set_iir_reduction(0);
    s.run(board, &mut Vec::new());
    s.nodes()
}

/// Mostly positions with few pieces, where the same position is reached by many routes and the tree
/// stays small even without a table. The DFRC arrays bring in the castling part of the key.
fn gate_fens() -> Vec<String> {
    let mut out: Vec<String> = support::ENDGAME_FENS
        .iter()
        .map(|f| (*f).to_string())
        .collect();
    out.push(support::standard_fen("startpos"));
    out.push(support::standard_fen("pos3"));
    let arrays = support::dfrc_arrays();
    out.push(arrays.first().expect("a DFRC array").2.clone());
    out.push(arrays.last().expect("a DFRC array").2.clone());
    // A position neither side can win ends every line at once, so a table has nothing to save
    // there.
    out.retain(|f| !support::position(f).is_insufficient_material());
    out
}

const GATE_DEPTH: u32 = 7;

/// A stored move also changes the order of the moves, which pruning and reductions depend on, so
/// one position may cost more with a table. That is why some are allowed to, and the total is what
/// must fall.
#[test]
fn the_table_saves_nodes() {
    let mut cheaper = 0;
    let fens = gate_fens();
    let (mut total_with, mut total_without) = (0u64, 0u64);
    for fen in &fens {
        let without = nodes_without_iir(&mut support::position(fen), GATE_DEPTH, &no_table());
        let with = nodes_without_iir(
            &mut support::position(fen),
            GATE_DEPTH,
            &table(transposition_table::DEFAULT_HASH_MB),
        );
        total_with += with;
        total_without += without;
        if with < without {
            cheaper += 1;
        }
    }
    println!(
        "depth {GATE_DEPTH}, {} positions: {total_without} nodes without the table, \
         {total_with} with, cheaper in {cheaper}",
        fens.len()
    );
    assert!(
        cheaper >= fens.len() - 6,
        "the table saved nothing in {} of {} positions",
        fens.len() - cheaper,
        fens.len()
    );
    // A table that never found anything would save nothing, so a saving of one fifth is enough to
    // show that this one works.
    assert!(
        total_with * 5 < total_without * 4,
        "{total_with} against {total_without} is not a saving worth a table"
    );
}

/// A child of the root is searched one ply less deep than the root, or as deep where its move gave
/// check, and no entry may claim more. A child cut by a margin keeps its entry from an earlier
/// iteration, so only half of the stored children need be at full depth.
#[test]
fn no_entry_claims_more_depth_than_was_searched() {
    let depth = 6u32;
    let (mut total_at_full_depth, mut total_children) = (0usize, 0usize);
    for fen in [
        support::standard_fen("startpos"),
        support::standard_fen("pos3"),
        support::ENDGAME_FENS[3].to_string(),
    ] {
        let tt = table(transposition_table::DEFAULT_HASH_MB);
        let mut b = support::position(&fen);
        let _ = search_with(&mut b, depth, &tt);
        let mut at_full_depth = 0;
        let mut children = 0;
        for m in generate_legal(&b).iter() {
            b.make_move(m);
            let gave_check = b.in_check();
            let entitled = if gave_check { depth } else { depth - 1 };
            if let Some(hit) = tt.probe(b.key()) {
                assert!(
                    u32::from(hit.depth) <= entitled,
                    "{fen}: a child of the root claims depth {} after a depth-{depth} \
                     search, and its move gave {}",
                    hit.depth,
                    if gave_check { "check" } else { "no check" }
                );
                if u32::from(hit.depth) == entitled {
                    at_full_depth += 1;
                }
                children += 1;
            }
            b.unmake_move(m);
        }
        total_at_full_depth += at_full_depth;
        total_children += children;
    }
    assert!(
        total_at_full_depth * 2 >= total_children && total_at_full_depth > 0,
        "only {total_at_full_depth} of {total_children} stored children were searched \
         to the depth their move entitled them to, so the claim above is not being \
         checked against anything"
    );
}

/// A cheaper repeat shows that the table was read. The move is not compared, because stored moves
/// change the order of the moves, and pruning by that order can change the answer.
#[test]
fn a_repeated_search_reuses_a_warm_table() {
    let fens = gate_fens();
    let mut warmed = 0;
    for fen in &fens {
        let tt = table(transposition_table::DEFAULT_HASH_MB);
        let (_, _, first_nodes) = search_with(&mut support::position(fen), GATE_DEPTH, &tt);
        let mut cheapest = first_nodes;
        for _ in 1..6 {
            let (_, _, nodes) = search_with(&mut support::position(fen), GATE_DEPTH, &tt);
            cheapest = cheapest.min(nodes);
        }
        if cheapest < first_nodes {
            warmed += 1;
        }
    }
    assert_eq!(
        warmed,
        fens.len(),
        "the table was cold in {} of {} positions, so this gate proved nothing there",
        fens.len() - warmed,
        fens.len()
    );
}

/// A mate kept at its distance from the root would read wrongly at another ply, and the engine
/// would announce a mate in four on two moves running.
#[test]
fn mate_distances_survive_a_warm_table() {
    // A mate in two is three plies, so depth 4 leaves one to spare.
    let positions = [
        ("8/7k/R7/8/8/8/8/1R4K1 w - - 0 1", mate_in(3)),
        ("7k/8/5K2/8/8/8/8/Q7 w - - 0 1", mate_in(3)),
        ("4r1k1/5ppp/8/3Q4/2B5/8/8/6K1 w - - 0 1", mate_in(3)),
        ("7k/8/6K1/8/8/8/8/1R6 w - - 0 1", mate_in(1)),
    ];
    for (fen, expected) in positions {
        let tt = table(transposition_table::DEFAULT_HASH_MB);
        for repeat in 0..4 {
            let (_, score, _) = search_with(&mut support::position(fen), 4, &tt);
            assert_eq!(score, expected, "{fen}: search {repeat} scored {score}");
        }
        // An entry stored at one depth is read here at another, which is where a mate score that
        // was not adjusted would show.
        for depth in [2, 3, 4, 5, 6] {
            let (_, score, _) = search_with(&mut support::position(fen), depth, &tt);
            if depth >= 4 {
                assert_eq!(score, expected, "{fen} at depth {depth}: scored {score}");
            }
        }
    }

    // Being mated must keep its distance too.
    let fen = "7k/8/6K1/8/8/8/8/1R6 b - - 0 1";
    let tt = table(transposition_table::DEFAULT_HASH_MB);
    for depth in [3, 4, 5, 6, 5, 4, 3] {
        let (_, score, _) = search_with(&mut support::position(fen), depth, &tt);
        assert_eq!(score, mated_in(2), "depth {depth}: scored {score}");
    }
}

#[test]
fn an_entry_with_only_a_move_does_not_answer_the_main_search() {
    let stop = AtomicBool::new(false);
    let move_only = -32_001;
    for bound in [Bound::Lower, Bound::Upper, Bound::Exact] {
        let searched = |stored_depth| {
            let tt = table(1);
            let mut board = support::position(&support::standard_fen("kiwipete"));
            let first = generate_legal(&board).as_slice()[0];
            tt.store(board.key(), first, move_only, stored_depth, bound);
            let mut search = Search::new(&stop, &tt);
            let value = search.node_window(&mut board, 3, 1, points(99), points(100));
            (value, search.nodes())
        };
        let (value, nodes) = searched(9);
        assert!(nodes > 1, "{bound:?}");
        assert_eq!((value, nodes), searched(0), "{bound:?}");
    }
}

#[test]
fn a_mate_stored_at_one_ply_is_right_at_another() {
    let stop = AtomicBool::new(false);
    let mating: fn(usize) -> Score = |ply| mate_in(ply + 3);
    let mated: fn(usize) -> Score = |ply| mated_in(ply + 2);
    for (fen, expected) in [
        ("7k/8/5K2/8/8/8/8/Q7 w - - 0 1", mating),
        ("7k/8/6K1/8/8/8/8/1R6 b - - 0 1", mated),
    ] {
        let tt = table(1);
        for (ply, stored) in [(5, false), (1, true), (9, true)] {
            let mut search = Search::new(&stop, &tt);
            let mut board = support::position(fen);
            let value = search.node_window(&mut board, 4, ply, -INFINITE, INFINITE);
            assert_eq!(value, expected(ply), "{fen} at ply {ply}");
            assert_eq!(search.nodes() == 1, stored, "{fen} at ply {ply}");
        }
    }
}

/// Sent one line at a time, because a `quit` sent with the rest would stop the search before it
/// printed the line this reads.
fn three_searches(setup: &str, between: &[&str]) -> Vec<u64> {
    let go = format!("go depth {GATE_DEPTH}");
    let mut engine = support::Engine::spawn();
    engine.sync();
    let mut counts = Vec::new();
    for round in 0..3 {
        if round == 2 {
            for line in between {
                engine.send(line);
            }
        }
        engine.send(setup);
        engine.send(&go);
        let lines = engine.read_until("bestmove ");
        let info = lines
            .iter()
            .rfind(|l| l.starts_with(&format!("info depth {GATE_DEPTH} ")))
            .unwrap_or_else(|| panic!("no completed iteration in {lines:?}"));
        let toks: Vec<&str> = info.split_whitespace().collect();
        let at = toks.iter().position(|t| *t == "nodes").expect("nodes");
        counts.push(toks[at + 1].parse().expect("a node count"));
    }
    engine.quit();
    counts
}

#[test]
fn ucinewgame_makes_the_next_search_cold() {
    let setup = format!("position fen {}", support::standard_fen("startpos"));
    let counts = three_searches(&setup, &["ucinewgame"]);
    assert!(
        counts[1] < counts[0],
        "the second search was not cheaper, so the table is not being kept: {counts:?}"
    );
    assert_eq!(
        counts[2], counts[0],
        "the search after ucinewgame did not start cold: {counts:?}"
    );
}

/// Even at the size already in use, because every new size is a new table.
#[test]
fn setting_hash_makes_the_next_search_cold() {
    let setup = format!("position fen {}", support::standard_fen("startpos"));
    let same = format!(
        "setoption name Hash value {}",
        transposition_table::DEFAULT_HASH_MB
    );
    let counts = three_searches(&setup, &[&same]);
    assert!(counts[1] < counts[0], "{counts:?}");
    assert_eq!(
        counts[2], counts[0],
        "the search after setting Hash did not start cold: {counts:?}"
    );
}

/// The search uses `touch` to ask for a bucket before it needs it. That must never change what a
/// probe answers, for a key that is stored or for one that is not.
#[test]
fn a_probe_after_a_touch_answers_as_one_without() {
    let tt = table(1);
    let mut rng = Rng::new(0x5eed_cafe);
    let legal = generate_legal(&Board::from_fen(cadence_core::START_FEN).expect("the start"));
    let mut keys = Vec::new();
    for _ in 0..20_000 {
        let key = rng.next_u64();
        let mv = legal.as_slice()[rng.below(legal.len())];
        let bound = [Bound::Lower, Bound::Upper, Bound::Exact][rng.below(3)];
        let score = i16::try_from(rng.below(2001)).expect("a score") - 1000;
        let depth = u8::try_from(rng.below(30)).expect("a depth");
        tt.store(key, mv, score, depth, bound);
        keys.push(key);
    }
    keys.extend((0..20_000).map(|_| rng.next_u64()));
    let mut hits = 0;
    for &key in &keys {
        let plain = tt.probe(key);
        tt.touch(key);
        assert_eq!(tt.probe(key), plain, "key {key:#x}");
        hits += usize::from(plain.is_some());
    }
    assert!(hits > 1_000, "only {hits} of the probes found an entry");
}
