// SPDX-License-Identifier: GPL-3.0-or-later

//! The order that moves are tried in, checked by itself and by the nodes it saves in a search. A
//! move from the table or a killer slot may not exist in this position, and playing it would crash
//! the engine even in a release build, so such a move must never be let in.

mod support;

#[path = "ordering/stored_move.rs"]
mod stored_move;

#[path = "ordering/captures.rs"]
mod captures;

#[path = "ordering/killers.rs"]
mod killers;

use std::sync::atomic::AtomicBool;

use cadence_core::fen::FenStyle;
use cadence_core::position::Board;
use cadence_core::{Move, generate_legal};
use cadence_engine::picker::{Tables, noisy_key, sort_from};
use cadence_engine::position::Position;
use cadence_engine::score::Score;
use cadence_engine::search::Limits;
use cadence_engine::static_exchange::see;
use cadence_engine::transposition_table::{self, Table};
use support::board;

fn search_with(board: &mut Position, depth: u32, tt: &Table) -> (Move, Score, u64) {
    let stop = AtomicBool::new(false);
    let mut sink = Vec::new();
    let mut s = support::search(Limits::depth(depth), &stop, tt);
    let best = s.run(board, &mut sink);
    (best, s.reported_score(), s.nodes())
}

/// The positions of `tests/transposition_table/search.rs`, and also the two that are left out there
/// because neither side can win.
fn deep_fens() -> Vec<String> {
    let mut out: Vec<String> = support::ENDGAME_FENS
        .iter()
        .map(|f| (*f).to_string())
        .collect();
    out.push(support::standard_fen("startpos"));
    out.push(support::standard_fen("pos3"));
    let arrays = support::dfrc_arrays();
    out.push(arrays.first().expect("a DFRC array").2.clone());
    out.push(arrays.last().expect("a DFRC array").2.clone());
    out
}

/// The standard positions, two endgames, and the first and last of the DFRC arrays, where castling
/// is written as the king taking its own rook.
fn dense_fens() -> Vec<String> {
    let mut out = support::standard_fens();
    let arrays = support::dfrc_arrays();
    out.push(arrays.first().expect("a DFRC array").2.clone());
    out.push(arrays.last().expect("a DFRC array").2.clone());
    out.push(support::ENDGAME_FENS[3].to_string());
    out.push(support::ENDGAME_FENS[6].to_string());
    out
}

fn table() -> Table {
    Table::new(transposition_table::DEFAULT_HASH_MB).expect("a default-sized transposition table")
}

const NO_KILLERS: [Move; 2] = [Move::NULL; 2];

/// These five ranks only have to come in the right order below every noisy move, whose keys run
/// from -64 to 101. They are not the picker's own values, so that the tests do not repeat its
/// constants.
const KILLER_ONE: i32 = -1_000;

const KILLER_TWO: i32 = -1_001;

const LOSING_BASE: i32 = -10_000;

const QUIET_RANK: i32 = -100_000;

const LAST_BASE: i32 = -1_000_000;

/// The expected order, written out here so that the picker is not compared with itself: noisy moves
/// (captures and promotions) that lose nothing, the two killers, losing promotions, the other quiet
/// moves, then losing captures. The exchange itself is read from the engine's `see`, because only
/// where its answer puts a move is tested here.
fn rank_with(b: &Board, m: Move, killers: [Move; 2]) -> i32 {
    if m.is_noisy() {
        if losing_capture(b, m) {
            LAST_BASE + noisy_key(b, m)
        } else if see(b, m) < 0 {
            LOSING_BASE + noisy_key(b, m)
        } else {
            noisy_key(b, m)
        }
    } else if m == killers[0] {
        KILLER_ONE
    } else if m == killers[1] {
        KILLER_TWO
    } else {
        QUIET_RANK
    }
}

/// A promotion that loses material is not one of these, because it is tried right after the
/// killers.
fn losing_capture(b: &Board, m: Move) -> bool {
    m.is_noisy() && m.promotion_piece().is_none() && see(b, m) < 0
}

/// Both lists keep the generator's order.
fn losing_and_rest(b: &Board) -> (Vec<Move>, Vec<Move>) {
    let noisy: Vec<Move> = generate_legal(b).iter().filter(|m| m.is_noisy()).collect();
    let losing = noisy.iter().copied().filter(|&m| see(b, m) < 0).collect();
    let rest = noisy.iter().copied().filter(|&m| see(b, m) >= 0).collect();
    (losing, rest)
}

/// The corpus alone holds too few losing captures to test with, so every position one move on from
/// it is added.
fn corpus_and_children() -> Vec<String> {
    let mut out = Vec::new();
    for fen in support::corpus_fens() {
        let mut b = board(&fen);
        out.push(fen.clone());
        for m in generate_legal(&b).iter() {
            b.make_move(m);
            out.push(b.to_fen(FenStyle::Shredder));
            b.unmake_move(m);
        }
    }
    out
}

/// `Move::NULL` matches no move, so this is the order without killers.
fn rank(b: &Board, m: Move) -> i32 {
    rank_with(b, m, NO_KILLERS)
}

fn quiets(b: &Board) -> Vec<Move> {
    generate_legal(b).iter().filter(|m| !m.is_noisy()).collect()
}

fn sorted_with(fen: &str, start: usize, killers: [Move; 2]) -> (Board, Vec<Move>, Vec<Move>) {
    let b = board(fen);
    let generated: Vec<Move> = generate_legal(&b).iter().collect();
    let mut list = generate_legal(&b);
    sort_from(&b, &mut list, start, killers, &Tables::none());
    let after: Vec<Move> = list.iter().collect();
    (b, generated, after)
}

fn sorted(fen: &str, start: usize) -> (Board, Vec<Move>, Vec<Move>) {
    sorted_with(fen, start, NO_KILLERS)
}

/// Taken from the end of the list, because the first quiet moves generated would lead the others
/// without any sorting.
fn late_killers(b: &Board) -> [Move; 2] {
    let q = quiets(b);
    [q[q.len() - 1], q[q.len() - 2]]
}
