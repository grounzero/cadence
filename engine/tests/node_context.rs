// SPDX-License-Identifier: GPL-3.0-or-later

//! The search judges from how a parent searched a node whether it will be on the best line (`Pv`),
//! fail high (`Cut`) or fail low (`All`). The record of calls that some of these tests read exists
//! only in a debug build.

mod support;

use std::sync::atomic::AtomicBool;

#[cfg(debug_assertions)]
use cadence_engine::search::Call;
use cadence_engine::search::{Expected, Limits, Via};
use support::table;

fn positions() -> [String; 3] {
    [
        support::standard_fen("kiwipete"),
        MIDDLEGAME.to_string(),
        support::PAWN_ENDGAMES[0].to_string(),
    ]
}

use support::MIDDLEGAME;

/// Every case is written out, so that a change to any of them must also be made here.
#[test]
fn the_derivation_table() {
    use Expected::{All, Cut, Pv};
    let table = [
        (Pv, Via::First, Pv),
        (Cut, Via::First, All),
        (All, Via::First, Cut),
        (Pv, Via::Open, Pv),
        (Cut, Via::Open, Pv),
        (All, Via::Open, Pv),
        (Pv, Via::Reduced, Cut),
        (Cut, Via::Reduced, Cut),
        (All, Via::Reduced, Cut),
        (Pv, Via::Null, Cut),
        (Cut, Via::Null, All),
        (All, Via::Null, Cut),
    ];
    for (parent, via, child) in table {
        assert_eq!(parent.child(via), child, "{parent:?} via {via:?}");
    }
}

/// A debug build checks the kind of every call against its window, so running a whole search is the
/// test. It goes through the root, the aspiration windows and every rule that searches a child,
/// except the verification of a singular move, which needs a net.
#[test]
fn every_node_of_a_search_is_pv_exactly_where_its_window_is_open() {
    let stop = AtomicBool::new(false);
    for fen in positions() {
        let tt = table();
        let mut b = support::position(&fen);
        let mut s = support::search(Limits::depth(8), &stop, &tt);
        s.run(&mut b, &mut Vec::new());
        assert!(
            s.nodes() > 10_000,
            "{fen}: too small a tree to say anything"
        );
    }
}

/// The parent is the last node recorded one ply up inside the same verification. Below the root
/// only the null move and a verification choose a kind themselves: the null move must choose `All`,
/// and a verification its node's own kind, or `All` for a PV node.
#[cfg(debug_assertions)]
#[test]
fn every_child_is_derived_from_the_kind_its_parent_was_given() {
    let stop = AtomicBool::new(false);
    let mut verified = 0;
    // Only a search with a net asks the singular question, and only at a node below the root with
    // eight plies or more to go, so one position is searched with the net to depth 9.
    let mut searched: Vec<_> = positions()
        .into_iter()
        .map(|fen| (support::position(&fen), fen, 8))
        .collect();
    searched.push((support::netted(MIDDLEGAME), MIDDLEGAME.to_string(), 9));
    for (mut b, fen, depth) in searched {
        let tt = table();
        let mut s = support::search(Limits::depth(depth), &stop, &tt);
        s.trace_calls();
        s.run(&mut b, &mut Vec::new());
        // One path for each level of verification. The first is the search itself.
        let mut paths: Vec<Vec<Expected>> = vec![Vec::new()];
        let mut derived = 0;
        for call in s.calls() {
            let level = call.verifying as usize;
            paths.truncate(level + 1);
            let reentry = paths.len() == level;
            if reentry {
                let outer = paths[level - 1][call.ply];
                let kind = if outer == Expected::Pv {
                    Expected::All
                } else {
                    outer
                };
                assert_eq!((call.asked, call.kind), (None, kind), "{fen}: {call:?}");
                paths.push(paths[level - 1][..call.ply].to_vec());
                verified += 1;
            }
            let path = &mut paths[level];
            path.truncate(call.ply);
            assert_eq!(path.len(), call.ply, "{fen}: no parent recorded");
            match call.asked {
                Some((parent, via)) => {
                    assert_eq!(path.last(), Some(&parent), "{fen}: ply {}", call.ply);
                    assert_eq!(call.kind, parent.child(via), "{fen}: ply {}", call.ply);
                    derived += 1;
                }
                None if reentry => {}
                None if call.ply > 0 => assert_eq!(call.kind, Expected::All, "{fen}: {call:?}"),
                None => assert_eq!(call.kind, Expected::Pv, "{fen}: the root"),
            }
            path.push(call.kind);
        }
        assert!(derived > 10_000, "{fen}: too few calls to say anything");
    }
    assert!(verified > 0, "no verification was searched");
}

/// The first root move is expected to be on the best line, and each later one to cut in its null
/// window; one that beats alpha is searched again with an open window. With two lines, the second
/// leaves out the first line's move and must still follow this pattern.
#[cfg(debug_assertions)]
#[test]
fn the_roots_first_child_is_pv_and_its_later_children_are_cut_nodes() {
    use Expected::{Cut, Pv};
    let stop = AtomicBool::new(false);
    for lines in [1, 2] {
        let tt = table();
        let mut b = support::position(MIDDLEGAME);
        let mut s = support::search(Limits::depth(7), &stop, &tt);
        s.set_multipv(lines);
        s.trace_calls();
        s.run(&mut b, &mut Vec::new());
        let mut searches: Vec<Vec<Call>> = Vec::new();
        // A verification can start at ply 1, and its calls must not be taken for the root's. None
        // runs here, because this search has no net.
        for call in s.calls().iter().filter(|c| c.verifying == 0) {
            match call.ply {
                0 => searches.push(Vec::new()),
                1 => searches.last_mut().expect("the root first").push(*call),
                _ => {}
            }
        }
        assert!(
            searches.len() >= 7 * lines,
            "{lines} lines: too few root searches"
        );
        let mut reached = Vec::new();
        for (n, children) in searches.iter().enumerate() {
            let read: Vec<_> = children.iter().map(|c| (c.asked, c.kind, c.open)).collect();
            let at = format!("{lines} lines, root search {n}");
            assert_eq!(read[0], (Some((Pv, Via::First)), Pv, true), "{at}");
            for (j, pair) in read.windows(2).enumerate() {
                match pair[1] {
                    (Some((Pv, Via::Null)), Cut, false) => {}
                    (Some((Pv, Via::Open)), Pv, true) => {
                        assert_eq!(pair[0].0, Some((Pv, Via::Null)), "{at}, child {}", j + 1);
                    }
                    other => panic!("{at}, child {}: {other:?}", j + 1),
                }
            }
            reached.push(read.iter().filter(|c| c.0 != Some((Pv, Via::Open))).count());
        }
        // With the whole window open no root move can cut, so each line searches every move open to
        // it. The second line leaves out the first line's move, so it searches exactly one fewer.
        if lines == 2 {
            for (i, pair) in reached.chunks(2).enumerate() {
                assert_eq!(pair[1] + 1, pair[0], "iteration {}", i + 1);
            }
        }
    }
}
