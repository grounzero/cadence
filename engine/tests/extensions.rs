// SPDX-License-Identifier: GPL-3.0-or-later

//! In a search with a net, no line may be extended by more plies in all than the root depth. These
//! tests read the record of calls, which only debug builds keep.

#![cfg(debug_assertions)]

mod support;

use std::sync::atomic::AtomicBool;

use cadence_engine::search::Limits;
use support::table;

/// In the last two, lines of checks would run past twice the root depth if only the ply limited
/// them.
const CHECKING: [&str; 5] = [
    "7k/8/8/8/8/8/8/Q6K w - - 0 1",
    "1q5k/8/8/8/8/8/8/1Q5K w - - 0 1",
    "8/8/4k3/8/8/2Q5/8/4K2R w - - 0 1",
    "3qk3/8/8/8/8/8/8/3QK3 w - - 0 1",
    "4k3/8/8/8/8/8/q7/4K2Q w - - 0 1",
];

struct Counted {
    rises: usize,
    capped: usize,
    /// The ply of each call found too deep, with the root depth of its iteration.
    past: Vec<(usize, u32)>,
}

/// A call's parent is the last call recorded one ply up.
fn counted(fen: &str, depth: u32) -> Counted {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut b = support::netted(fen);
    let mut s = support::search(Limits::depth(depth), &stop, &tt);
    s.trace_calls();
    s.run(&mut b, &mut Vec::new());
    let mut out = Counted {
        rises: 0,
        capped: 0,
        past: Vec::new(),
    };
    let mut root = 0;
    let mut line: Vec<u32> = Vec::new();
    for call in s.calls() {
        if call.ply == 0 {
            assert_eq!(
                call.extensions, 0,
                "{fen}: the root at depth {}",
                call.depth
            );
            root = call.depth;
            line.clear();
            line.push(0);
            continue;
        }
        line.truncate(call.ply);
        assert_eq!(line.len(), call.ply, "{fen}: no parent recorded");
        let rise = call.extensions.checked_sub(line[call.ply - 1]);
        assert!(
            matches!(rise, Some(0 | 1)),
            "{fen}: {call:?} under {line:?}"
        );
        assert!(call.extensions <= root, "{fen}: {call:?} past {root}");
        out.rises += usize::from(rise == Some(1));
        out.capped += usize::from(call.extensions == root);
        if call.depth > 0 && call.ply + 1 > 2 * root as usize {
            out.past.push((call.ply, root));
        }
        line.push(call.extensions);
    }
    out
}

/// The rule itself is checked in `counted`. The totals here only show that lines were extended and
/// that some of them reached the limit.
#[test]
fn the_count_rises_by_the_extension_taken_and_stops_at_the_root_depth() {
    let mut rises = 0;
    let mut capped = 0;
    for fen in CHECKING {
        for depth in 1..=6 {
            let c = counted(fen, depth);
            rises += c.rises;
            capped += c.capped;
        }
    }
    for fen in support::standard_fens().iter().take(4) {
        rises += counted(fen, 6).rises;
    }
    assert!(rises > 1000, "only {rises} extensions counted");
    assert!(capped > 100, "only {capped} calls at the cap");
}

/// A node above the quiescence search has at least one ply of depth left. With extensions limited
/// to the root depth, it must therefore lie less than twice that depth from the root.
#[test]
fn no_interior_node_lies_past_twice_the_root_depth() {
    for fen in CHECKING {
        for depth in 1..=6 {
            let c = counted(fen, depth);
            assert!(
                c.past.is_empty(),
                "{fen}: depth {depth}, interior calls past the bound: {:?}",
                &c.past[..c.past.len().min(5)]
            );
        }
    }
}

/// Returns the calls that lie too far below some node of their line, and the number of singular
/// extensions. A verification starts again at its node's own ply, so its level is kept too, or the
/// node's later children would be compared with the verification and not with the node.
fn past_a_node(fen: &str, depth: u32) -> (Vec<(usize, u32, usize)>, u64) {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut b = support::netted(fen);
    let mut s = support::search(Limits::depth(depth), &stop, &tt);
    s.trace_calls();
    s.run(&mut b, &mut Vec::new());
    // Each call above the current one, as its ply, its depth and its level of verification.
    let mut line: Vec<(usize, u32, u32)> = Vec::new();
    let mut past = Vec::new();
    for call in s.calls() {
        while line.last().is_some_and(|&(ply, _, level)| {
            ply > call.ply || level > call.verifying || (ply == call.ply && level == call.verifying)
        }) {
            line.pop();
        }
        for &(ply, d, _) in &line {
            let reach = 2 * usize::try_from(d).expect("a depth") + 1;
            if d > 0 && call.ply - ply > reach {
                past.push((ply, d, call.ply));
            }
        }
        line.push((call.ply, call.depth, call.verifying));
    }
    (past, s.singular_extensions())
}

/// Deep enough that the singular question is asked, so that one line can hold both singular and
/// check extensions. The search's fifty-move checks rely on this limit.
#[test]
fn nested_extensions_keep_every_node_s_lines_to_twice_its_depth() {
    let mut singular = 0;
    let mut runs: Vec<(String, u32)> = CHECKING
        .iter()
        .flat_map(|fen| [(fen.to_string(), 10), (fen.to_string(), 11)])
        .collect();
    runs.push((support::standard_fens()[0].clone(), 9));
    for (fen, depth) in &runs {
        let (past, granted) = past_a_node(fen, *depth);
        singular += granted;
        assert!(
            past.is_empty(),
            "{fen}: depth {depth}, calls past a node's lines: {:?}",
            &past[..past.len().min(5)]
        );
    }
    assert!(singular > 10, "only {singular} singular extensions");
}
