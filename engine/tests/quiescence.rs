// SPDX-License-Identifier: GPL-3.0-or-later

//! The quiescence search settles captures, promotions and checks where the main search ends. A
//! small mistake in it still plays legal chess, so these tests use positions whose answer is known,
//! in both colours, and first check that each one is what it claims to be.

mod support;

#[path = "quiescence/horizon.rs"]
mod horizon;

#[path = "quiescence/order.rs"]
mod order;

#[path = "quiescence/bounds.rs"]
mod bounds;

use cadence_core::position::Board;
use cadence_core::{Colour, Move, PieceType, generate_legal, parse_uci};
use cadence_engine::eval;
use cadence_engine::position::Position;
use cadence_engine::score::Score;
use cadence_engine::score::points;

fn mv(board: &Board, uci: &str) -> Move {
    parse_uci(&generate_legal(board), uci)
        .unwrap_or_else(|| panic!("{uci} is not legal in {board:?}"))
}

fn mirror_uci(uci: &str) -> String {
    uci.chars()
        .map(|c| match c {
            '1'..='8' => char::from(b'9' - (c as u8 - b'0')),
            other => other,
        })
        .collect()
}

fn both_colours(fen: &str, uci: &str) -> [(String, String); 2] {
    [
        (fen.to_string(), uci.to_string()),
        (support::mirror_fen(fen), mirror_uci(uci)),
    ]
}

/// The usual piece values, written out here so that the tests do not rest on the engine's own.
fn value(pt: PieceType) -> i32 {
    match pt {
        PieceType::Pawn => 1,
        PieceType::Knight | PieceType::Bishop => 3,
        PieceType::Rook => 5,
        PieceType::Queen => 9,
        PieceType::King => 0,
    }
}

fn balance(b: &Board, c: Colour) -> i32 {
    let mut total = 0;
    for pt in PieceType::ALL {
        let v = value(pt);
        total += v * i32::try_from(b.pieces(c, pt).count()).expect("fits");
        total -= v * i32::try_from(b.pieces(c.flip(), pt).count()).expect("fits");
    }
    total
}

fn captures(b: &Board) -> Vec<Move> {
    generate_legal(b)
        .iter()
        .filter(|m| m.is_capture())
        .collect()
}

fn loses_material_to_a_recapture(b: &mut Position, bad: Move) -> bool {
    assert!(bad.is_capture(), "{bad:?} is not a capture");
    let us = b.side_to_move();
    let before = balance(b, us);
    b.make_move(bad);
    let mut worst = i32::MAX;
    for r in captures(b) {
        if r.to_sq() == bad.to_sq() {
            b.make_move(r);
            worst = worst.min(balance(b, us));
            b.unmake_move(r);
        }
    }
    b.unmake_move(bad);
    worst < before
}

/// What a search to depth 1 must score when no root move gives check and no reply is a capture or a
/// promotion.
fn best_static_reply(b: &mut Position) -> Score {
    let mut best = points(i32::MIN);
    for m in generate_legal(b).iter() {
        b.make_move(m);
        best = best.max(-eval::evaluate(b));
        b.unmake_move(m);
    }
    best
}

/// How many root moves a search to depth 1 visits twice: each one that beats all before it is
/// searched again with an open window. This holds only where a root move scores the static
/// evaluation it leads to, which each caller checks first.
fn root_re_searches(b: &mut Position) -> u64 {
    let mut best = points(i32::MIN);
    let mut re_searched = 0;
    for (i, m) in generate_legal(b).iter().enumerate() {
        b.make_move(m);
        let v = -eval::evaluate(b);
        b.unmake_move(m);
        if i > 0 && v > best {
            re_searched += 1;
        }
        best = best.max(v);
    }
    re_searched
}

/// After each of White's three king moves, Black's only capture, Qxb3, loses the queen. A side that
/// is not in check may decline to capture and stand on its evaluation (it "stands pat"), so White
/// scores the best static evaluation it can reach.
const STAND_PAT: &str = "7k/5q2/8/8/1p6/pP6/P7/7K w - - 0 1";

/// White's only move, Ng1, blocks the check and gives one back. Taking the knight loses Black's
/// queen and its seven king moves do not, but the sort puts the capture first.
const DEFENDED_BLOCKER: &str = "8/8/8/8/8/7N/4k1PP/q6K w - - 0 1";

fn fen(b: &Board) -> String {
    b.to_fen(cadence_core::fen::FenStyle::Shredder)
}
