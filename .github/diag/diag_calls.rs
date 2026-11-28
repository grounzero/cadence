// SPDX-License-Identifier: GPL-3.0-or-later

//! Every node of a traced search checked for a move searched twice or a first move skipped: each
//! node has one first child, which no later child repeats, and each later move is searched once,
//! as a null window, a reduced one, or those followed by their re-searches.

mod support;

use cadence_core::position::Board;
use cadence_engine::position::Position;
use cadence_engine::tt::Table;
use cadence_nnue::AnyNetwork;
use cadence_nnue::net::EMBEDDED;

use std::sync::atomic::AtomicBool;

use cadence_core::Move;
use cadence_engine::search::{Call, Limits, Via};

/// With the net this build ships, as play searches; the handcrafted evaluation answers otherwise.
fn net_position(fen: &str) -> Position {
    let board = Board::from_fen(fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
    let net = AnyNetwork::shipped(EMBEDDED).expect("a build that ships a net");
    Position::with_net(board, net.expect("the shipped net loads"))
}

const CASES: &[(&str, &str, u32)] = &[
    ("KQ v K", "8/2k5/8/8/8/8/1Q6/K7 w - - 0 1", 16),
    ("KQ v K", "8/2k5/8/8/8/8/1Q6/K7 w - - 0 1", 17),
    ("KR v K", "8/2k5/8/8/8/8/1R6/K7 w - - 0 1", 14),
    ("KBN v K (bench 25)", "8/8/8/8/3k4/8/8/2BNK3 w - - 0 1", 12),
    ("mate in 2, queen and bishop", "4r1k1/5ppp/8/3Q4/2B5/8/8/6K1 w - - 0 1", 10),
    ("mate in 3, two rooks", "R7/8/8/2K5/8/1R6/8/3k4 w - - 0 1", 10),
    ("bench 2", "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1", 9),
    ("bench 19", "2rq1rk1/pb2bppp/1pn1pn2/8/2BP4/2N1PN2/PPQ2PPP/2R2RK1 w - - 4 14", 9),
];

/// The vias one later move may be searched by, in order.
fn valid_run(vias: &[Via]) -> bool {
    matches!(
        vias,
        [Via::Null]
            | [Via::Null, Via::Open]
            | [Via::Reduced]
            | [Via::Reduced, Via::Null]
            | [Via::Reduced, Via::Null, Via::Open]
    )
}

/// The problems at one node, from its children in order.
fn check(children: &[(Move, Via)], problems: &mut Vec<String>) {
    let Some(first) = children.iter().position(|&(_, v)| v == Via::First) else {
        return;
    };
    let first_move = children[first].0;
    let later = &children[first + 1..];
    if later.iter().any(|&(_, v)| v == Via::First) {
        problems.push("two first children".to_string());
    }
    if later.iter().any(|&(m, _)| m == first_move) {
        problems.push(format!("the first move {first_move:?} searched again"));
    }
    let mut seen: Vec<Move> = Vec::new();
    let mut i = 0;
    while i < later.len() {
        let m = later[i].0;
        let mut j = i;
        while j < later.len() && later[j].0 == m {
            j += 1;
        }
        let vias: Vec<Via> = later[i..j].iter().map(|&(_, v)| v).collect();
        if seen.contains(&m) {
            problems.push(format!("{m:?} searched in two separate runs"));
        } else if !valid_run(&vias) {
            problems.push(format!("{m:?} searched as {vias:?}"));
        }
        seen.push(m);
        i = j;
    }
}

#[cfg(debug_assertions)]
#[test]
#[ignore = "a diagnostic, run by hand"]
fn no_move_is_searched_twice_or_skipped() {
    let stop = AtomicBool::new(false);
    for &(name, fen, depth) in CASES {
        let tt = Table::new(16).expect("a 16 MB table");
        let mut b = net_position(fen);
        // Capped, so a tree that explodes is traced in part rather than run out of memory.
        let limits = Limits {
            nodes: Some(20_000_000),
            ..Limits::depth(depth)
        };
        let mut s = support::search(limits, &stop, &tt);
        s.trace_calls();
        s.run(&mut b, &mut std::io::sink());
        let calls: &[Call] = s.calls();
        // The open node at each ply and its children so far.
        let mut open: Vec<Vec<(Move, Via)>> = Vec::new();
        let mut problems = Vec::new();
        let mut nodes = 0_u64;
        for call in calls {
            while open.len() > call.ply {
                let children = open.pop().expect("an open node");
                check(&children, &mut problems);
                nodes += 1;
            }
            if let (Some(parent), Some((_, via))) = (open.last_mut(), call.asked) {
                if !call.moved.is_null() {
                    parent.push((call.moved, via));
                }
            }
            open.push(Vec::new());
        }
        while let Some(children) = open.pop() {
            check(&children, &mut problems);
            nodes += 1;
        }
        problems.sort();
        problems.dedup();
        println!(
            "CALLS | {name} | {depth} | {} calls, depth {} completed | {nodes} nodes checked | {} distinct problems",
            calls.len(),
            s.completed_depth(),
            problems.len()
        );
        for p in problems.iter().take(10) {
            println!("CALLS |   {p}");
        }
    }
}
