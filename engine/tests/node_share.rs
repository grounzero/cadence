// SPDX-License-Identifier: GPL-3.0-or-later

//! The share of a completed iteration's root nodes that lay under its best move, which a clocked
//! search reads to stop early on a settled root or late on a contested one.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::Move;
use cadence_engine::search::{Limits, Search};
use cadence_engine::tt::Table;
use support::table;

const KIWIPETE: &str = "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1";
const RECAPTURES: &str = "4k3/8/8/8/3q4/1N3N2/PPP3PP/4K3 w - - 0 1";
const MIDDLEGAME: &str = "2rq1rk1/pb2bppp/1pn1pn2/8/2BP4/2N1PN2/PPQ2PPP/2R2RK1 w - - 4 14";

/// What one fixed-depth search of a position reports about its root.
struct Read {
    nodes: u64,
    root_searches: u64,
    root_nodes: Vec<(Move, u64)>,
    roots: Vec<Move>,
    shares: Vec<u32>,
}

fn read_of(search: &Search<'_>) -> Read {
    let roots: Vec<Move> = search.iteration_roots().iter().map(|&(m, _)| m).collect();
    let shares = search.iteration_shares().to_vec();
    assert_eq!(
        shares.len(),
        roots.len(),
        "a share for each completed iteration"
    );
    Read {
        nodes: search.nodes(),
        root_searches: search.root_searches(),
        root_nodes: search.root_nodes().to_vec(),
        roots,
        shares,
    }
}

/// A fresh search on a fresh table, so a shallower search is the deeper one's first iterations.
fn searched(fen: &str, limits: Limits, lines: usize) -> Read {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut search = support::search(limits, &stop, &tt);
    search.set_multipv(lines);
    search.run(&mut support::position(fen), &mut std::io::sink());
    read_of(&search)
}

/// Thousandths of the counted nodes under `best`, computed apart from the engine's own.
fn share_of(root_nodes: &[(Move, u64)], best: Move) -> u32 {
    let total: u64 = root_nodes.iter().map(|&(_, n)| n).sum();
    let under: u64 = root_nodes
        .iter()
        .filter(|&&(m, _)| m == best)
        .map(|&(_, n)| n)
        .sum();
    u32::try_from(under * 1000 / total.max(1)).expect("a share")
}

/// Each iteration's nodes are its root visits and the nodes under its root moves, and its share
/// is its first line's move's part of them. Returns how many iterations searched the root more
/// than once a line.
fn attributed(fen: &str, depths: std::ops::RangeInclusive<u32>, lines: usize) -> usize {
    let mut widened = 0;
    for depth in depths {
        let (before, after) = (
            searched(fen, Limits::depth(depth - 1), lines),
            searched(fen, Limits::depth(depth), lines),
        );
        let under: u64 = after.root_nodes.iter().map(|&(_, n)| n).sum();
        let visits = after.root_searches - before.root_searches;
        let at = format!("{fen}: depth {depth}, {lines} lines");
        assert_eq!(after.nodes - before.nodes, under + visits, "{at}");
        assert!(visits >= lines as u64, "{at}: {visits} root searches");
        widened += usize::from(visits > lines as u64);
        let best = *after.roots.last().expect("a completed iteration");
        let share = *after.shares.last().expect("a share");
        assert_eq!(share, share_of(&after.root_nodes, best), "{at}");
        assert_eq!(
            after.shares[..before.shares.len()],
            before.shares[..],
            "{at}"
        );
    }
    widened
}

/// A share is a part of the whole at every iteration of every position.
#[test]
fn a_share_is_at_most_the_whole_root() {
    for fen in [KIWIPETE, RECAPTURES, "8/8/8/4k3/8/8/4P3/4K3 w - - 0 1"] {
        let read = searched(fen, Limits::depth(7), 1);
        assert_eq!(read.shares.len(), 7, "{fen}");
        assert!(
            read.shares.iter().all(|&s| s <= 1000),
            "{fen}: {:?}",
            read.shares
        );
    }
}

/// With one legal move every node of the root lies under it. The queen's check from d2 is held by
/// the pawn, so the king's step to f1 is all there is.
#[test]
fn a_root_with_one_legal_move_gives_it_the_whole_share() {
    let read = searched("4k3/8/8/8/8/4p3/3q4/4K2R w K - 0 1", Limits::depth(6), 1);
    assert_ne!(read.shares.len(), 0, "a completed iteration");
    assert!(read.shares.iter().all(|&s| s == 1000), "{:?}", read.shares);
}

/// Every root move's searches are counted under it, an aspiration window's re-searches included.
#[test]
fn each_root_node_is_counted_under_the_root_move_it_lay_under() {
    let widened: usize = [KIWIPETE, RECAPTURES, MIDDLEGAME]
        .into_iter()
        .map(|fen| attributed(fen, 2..=8, 1))
        .sum();
    assert!(
        widened > 0,
        "no aspiration window failed, so no re-search was counted"
    );
}

/// Under `MultiPV` every line's searches count, and the share is the first line's move's.
#[test]
fn every_line_counts_and_the_first_line_owns_the_share() {
    for fen in [KIWIPETE, MIDDLEGAME] {
        attributed(fen, 2..=6, 3);
    }
}

/// An iteration cut short records no share, and the ones completed before it are a full search's.
#[test]
fn an_interrupted_iteration_records_no_share() {
    let full = searched(MIDDLEGAME, Limits::depth(8), 1);
    let mut cut = 0;
    for nodes in [2_000, 9_000, 40_000, 150_000] {
        let read = searched(
            MIDDLEGAME,
            Limits {
                nodes: Some(nodes),
                ..Limits::depth(8)
            },
            1,
        );
        let done = read.shares.len();
        assert_eq!(
            read.shares[..],
            full.shares[..done],
            "stopped at {nodes} nodes"
        );
        cut += usize::from(done < full.shares.len());
    }
    assert!(cut > 0, "no node limit cut an iteration short");
}

/// A search object reused for a second `go` keeps nothing of the first one's shares or counts.
#[test]
fn a_second_go_on_the_same_search_reads_its_own_root() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(16).expect("a 16 MB table");
    let mut search = support::search(Limits::depth(7), &stop, &tt);
    search.run(&mut support::position(KIWIPETE), &mut std::io::sink());
    search.set_limits(Limits::depth(5));
    search.run(&mut support::position(RECAPTURES), &mut std::io::sink());
    let read = read_of(&search);
    assert_eq!(read.shares.len(), 5, "{:?}", read.shares);
    let legal = cadence_core::generate_legal(&support::position(RECAPTURES));
    assert_eq!(read.root_nodes.len(), legal.len());
    assert!(
        read.root_nodes
            .iter()
            .all(|&(m, _)| legal.iter().any(|l| l == m))
    );
    let best = *read.roots.last().expect("a completed iteration");
    assert_eq!(
        *read.shares.last().expect("a share"),
        share_of(&read.root_nodes, best)
    );
}
