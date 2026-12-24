// SPDX-License-Identifier: GPL-3.0-or-later

//! What the table does to a search, and the prefetch before a probe.

use std::sync::atomic::AtomicBool;

use cadence_core::generate_legal;
use cadence_core::position::Board;
use cadence_engine::position::Position;
use cadence_engine::score::{mate_in, mated_in};
use cadence_engine::search::Limits;
use cadence_engine::transposition_table::{self, Bound, Table};

use super::{no_table, search_with, table};
use crate::support::{self, Rng};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// With the reduction for a missing table move set to zero, since it would shorten every node of
/// the arm with no table.
fn nodes_without_iir(board: &mut Position, depth: u32, tt: &Table) -> u64 {
    let stop = AtomicBool::new(false);
    let mut s = support::search(Limits::depth(depth), &stop, tt);
    s.set_iir_reduction(0);
    s.run(board, &mut Vec::new());
    s.nodes()
}

/// Not the corpus: at depth three nothing transposes, and at `GATE_DEPTH` Kiwipete is 2.3 billion
/// nodes. Endgame seeds make transpositions dense and trees small; the DFRC arrays put the castling
/// half of the key in the gate.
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
    // A position neither side can win ends every line at once, so a table has nothing to save.
    out.retain(|f| !support::position(f).is_insufficient_material());
    out
}

const GATE_DEPTH: u32 = 7;

// ---------------------------------------------------------------------------
// What the table does to a search
// ---------------------------------------------------------------------------

/// The baseline, a table of no buckets, reproduces the tableless engine's count exactly. A hit
/// reorders what index-keyed reductions and pruning read, so per position saving is the rule and
/// not an invariant; the aggregate carries the force.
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
    // A table that never hits counts as many nodes as none, and this one took nine tenths off while
    // a side far ahead still had its checks extended.
    assert!(
        total_with * 5 < total_without * 4,
        "{total_with} against {total_without} is not a saving worth a table"
    );
}

/// A child is stored at exactly D-1, or D where its move gave check, so this also pins the
/// extension at one ply on checking moves only; nothing may claim more than D. Coverage is over the
/// set, because a root child returning from the margins keeps a shallower iteration's entry, which
/// is no overstatement.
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
            // What this child was entitled to: one ply back if the move
            // gave check, and nothing otherwise.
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

/// The second search must be cheaper, or the table was cold and nothing observed proved anything.
/// Same-move stability across repeats is not asserted, since index-keyed pruning can change the
/// move a repeat finds.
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

/// A mate stored at the root's scale presents as mate in four announced twice in a row.
#[test]
fn mate_distances_survive_a_warm_table() {
    // Mate in two, three plies, found at depth four (the mated side is
    // found to have no moves only at a node that generates them).
    let positions = [
        ("8/7k/R7/8/8/8/8/1R4K1 w - - 0 1", mate_in(3)),
        ("7k/8/5K2/8/8/8/8/Q7 w - - 0 1", mate_in(3)),
        ("4r1k1/5ppp/8/3Q4/2B5/8/8/6K1 w - - 0 1", mate_in(3)),
        // Mate in one, and being mated in one.
        ("7k/8/6K1/8/8/8/8/1R6 w - - 0 1", mate_in(1)),
    ];
    for (fen, expected) in positions {
        let tt = table(transposition_table::DEFAULT_HASH_MB);
        for repeat in 0..4 {
            let (_, score, _) = search_with(&mut support::position(fen), 4, &tt);
            assert_eq!(score, expected, "{fen}: search {repeat} scored {score}");
        }
        // The same table, now at other depths: an entry written at one
        // depth is read at another, which is where an unadjusted mate
        // score surfaces.
        for depth in [2, 3, 4, 5, 6] {
            let (_, score, _) = search_with(&mut support::position(fen), depth, &tt);
            if depth >= 4 {
                assert_eq!(score, expected, "{fen} at depth {depth}: scored {score}");
            }
        }
    }

    // Being mated keeps its distance too, at every depth past the mate.
    let fen = "7k/8/6K1/8/8/8/8/1R6 b - - 0 1";
    let tt = table(transposition_table::DEFAULT_HASH_MB);
    for depth in [3, 4, 5, 6, 5, 4, 3] {
        let (_, score, _) = search_with(&mut support::position(fen), depth, &tt);
        assert_eq!(score, mated_in(2), "depth {depth}: scored {score}");
    }
}

/// Interactive rather than piped: `quit` stops a running search, so a piped session prints no
/// `info` line to read.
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

/// Through the binary, where a GUI sends the command.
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

/// Even at the size already in use: a new size is a new table, not a resized one.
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

// ---------------------------------------------------------------------------
// The prefetch before a probe
// ---------------------------------------------------------------------------

/// A table seeded with random entries answers every probe alike after `touch` and without it, for
/// keys stored and keys not, so the prefetch the search issues changes no answer.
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
