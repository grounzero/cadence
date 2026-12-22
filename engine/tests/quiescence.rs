// SPDX-License-Identifier: GPL-3.0-or-later

//! Quiescence has no perft: a slightly wrong stand-pat or noisy set plays legal chess and passes
//! every test that does not know the answer. These pin, at depth one and in both colours, the
//! behaviours that define it, each constructed position checked for what it claims first.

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

/// The ranks flip, the files stay.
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

/// For the in-test material arithmetic only.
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

/// The mover's balance after the worst recapture is below its balance before the capture.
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

/// The depth-one score of a search whose horizon is quiet.
fn best_static_reply(b: &mut Position) -> Score {
    let mut best = points(i32::MIN);
    for m in generate_legal(b).iter() {
        b.make_move(m);
        best = best.max(-eval::evaluate(b));
        b.unmake_move(m);
    }
    best
}

/// A root move strictly better than everything before it is searched twice, in the null window and
/// again in the full one. Sound only where a root move's value is minus the static evaluation it
/// leads to, which each caller establishes first.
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

// ---------------------------------------------------------------------------
// Standing pat
// ---------------------------------------------------------------------------

/// After each of White's three king moves Black's only capture, Qxb3, loses the queen. The side to
/// move is never obliged to capture, so the depth-one score is the best static reply.
const STAND_PAT: &str = "7k/5q2/8/8/1p6/pP6/P7/7K w - - 0 1";

// ---------------------------------------------------------------------------
// The order the check evasions are tried in
// ---------------------------------------------------------------------------

/// Ng1, White's only move, blocks and gives check from a defended square, so Qxg1 loses the queen
/// while the seven king moves keep it. The sort puts the losing capture first.
const DEFENDED_BLOCKER: &str = "8/8/8/8/8/7N/4k1PP/q6K w - - 0 1";

// ---------------------------------------------------------------------------
// Losing captures are not searched
// ---------------------------------------------------------------------------

fn fen(b: &Board) -> String {
    b.to_fen(cadence_core::fen::FenStyle::Shredder)
}
