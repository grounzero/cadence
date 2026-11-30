// SPDX-License-Identifier: GPL-3.0-or-later

//! The share of a completed iteration's root nodes that lay under its best move, which a clocked
//! search reads to stop early on a settled root or late on a contested one.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::Move;
use cadence_engine::search::{Limits, Search};
use cadence_engine::time::{
    Budget, SHARE_PIVOT, SHARE_SCALE_MAX, SHARE_SCALE_MIN, share_scale, soft_for_share,
    starts_another, starts_another_by_share,
};
use cadence_engine::tt::Table;
use support::table;

const KIWIPETE: &str = "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1";
const RECAPTURES: &str = "4k3/8/8/8/3q4/1N3N2/PPP3PP/4K3 w - - 0 1";
const QUEEN_EN_PRISE: &str = "4k3/8/8/8/3q4/5N2/PPP3PP/4K3 w - - 0 1";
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

// ---------------------------------------------------------------------------
// The rule that reads the share
// ---------------------------------------------------------------------------

/// Never off its rails, and never more time for a larger share, in any run class.
#[test]
fn the_share_scale_stays_on_its_rails_and_falls_as_the_share_grows() {
    for run in 0..=12 {
        let scales: Vec<u64> = (0..=1000).map(|s| share_scale(run, Some(s))).collect();
        assert!(
            scales
                .iter()
                .all(|s| (SHARE_SCALE_MIN..=SHARE_SCALE_MAX).contains(s)),
            "run {run}"
        );
        assert!(scales.windows(2).all(|w| w[1] <= w[0]), "run {run}");
        assert_eq!(scales[0], SHARE_SCALE_MAX, "run {run}: no share at all");
        assert_eq!(scales[1000], SHARE_SCALE_MIN, "run {run}: the whole root");
    }
}

/// Before any completed iteration, under `movetime`, and at a root with one move the share is
/// neutral; past the hard budget it never reaches.
#[test]
fn the_share_is_neutral_where_it_says_nothing_and_never_passes_hard() {
    let b = Budget {
        soft: 1_000,
        hard: 3_000,
    };
    assert_eq!(share_scale(5, None), 1000);
    let movetime = Limits {
        movetime: Some(1_000),
        ..Limits::default()
    };
    assert_eq!(soft_for_share(&movetime, b, 1_590, SHARE_SCALE_MAX), 1_590);
    let clock = Limits {
        time: [Some(60_000), Some(60_000)],
        ..Limits::default()
    };
    assert_eq!(soft_for_share(&clock, b, 2_900, SHARE_SCALE_MAX), b.hard);
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut search = support::search(Limits::depth(6), &stop, &tt);
    search.run(
        &mut support::position("4k3/8/8/8/8/4p3/3q4/4K2R w K - 0 1"),
        &mut std::io::sink(),
    );
    assert_eq!(search.iteration_shares().last(), Some(&1000));
    assert_eq!(search.share_scale(), 1000, "one legal move");
}

/// A queen won by the only capture holds the root's nodes once the move has stood, above the pivot
/// of the longest run class.
#[test]
fn a_forced_capture_reads_above_the_settled_pivot() {
    let read = searched(QUEEN_EN_PRISE, Limits::depth(9), 1);
    let pivot = u32::try_from(SHARE_PIVOT[2]).expect("a share");
    let settled: Vec<u32> = (4..read.roots.len())
        .filter(|&d| read.roots[d - 4..=d].iter().all(|&m| m == read.roots[d]))
        .map(|d| read.shares[d])
        .collect();
    assert!(settled.len() >= 3, "{:?}", read.roots);
    assert!(settled.iter().all(|&s| s > pivot), "{settled:?}");
}

/// An iteration whose best move has just changed spent much of the root refuting the old one, so
/// over the bench positions such iterations read under the longest run class's pivot.
#[test]
fn an_iteration_whose_move_just_changed_reads_under_the_settled_pivot() {
    let (mut changed, mut held) = (Vec::new(), Vec::new());
    for fen in cadence_engine::bench::positions().into_iter().take(12) {
        let read = searched(fen, Limits::depth(9), 1);
        for d in 4..read.roots.len() {
            if read.roots[d] != read.roots[d - 1] {
                changed.push(u64::from(read.shares[d]));
            } else if read.roots[d - 4..=d].iter().all(|&m| m == read.roots[d]) {
                held.push(u64::from(read.shares[d]));
            }
        }
    }
    assert!(
        changed.len() >= 5 && held.len() >= 5,
        "{changed:?} {held:?}"
    );
    let mean = |v: &[u64]| v.iter().sum::<u64>() / v.len() as u64;
    assert!(mean(&changed) < SHARE_PIVOT[2], "{changed:?}");
    assert!(mean(&changed) < mean(&held), "{changed:?} against {held:?}");
}

/// At a run of five, where the stability scale alone allows 1.59 soft budgets, a root its move
/// holds stops an iteration earlier and a contested one is given the iteration it would refuse.
#[test]
fn a_settled_root_stops_sooner_and_a_contested_one_later() {
    let clock = Limits {
        time: [Some(60_000), Some(60_000)],
        ..Limits::default()
    };
    let b = Budget {
        soft: 1_000,
        hard: 3_000,
    };
    let run = 5;
    let goes_on = |elapsed: u64, share: Option<u32>| {
        starts_another_by_share(&clock, b, &[elapsed], run, share_scale(run, share), 1000, 0)
    };
    assert!(
        goes_on(1_300, None) && !goes_on(1_300, Some(1000)),
        "settled"
    );
    assert!(
        !goes_on(1_700, None) && goes_on(1_700, Some(300)),
        "contested"
    );
    assert_eq!(
        goes_on(1_300, None),
        starts_another(&clock, b, &[1_300], run, 1000, 0),
        "neutral is today's rule"
    );
}
