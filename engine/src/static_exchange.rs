// SPDX-License-Identifier: GPL-3.0-or-later

//! Works out what a move wins or loses once both sides have finished capturing on its square. In
//! turn, each side either stops or captures with the least valuable piece that may legally do so,
//! and a pawn that reaches the last rank becomes a queen.

#[cfg(feature = "counters")]
use std::cell::Cell;

use cadence_core::attacks;
use cadence_core::position::Board;
use cadence_core::types::Rank;
use cadence_core::{Bitboard, Colour, Move, PieceType, Square};

/// A knight and a bishop count the same, so that exchanging one for the other comes out even. The
/// king's zero is never counted, because nothing may take a king that has captured.
pub const VALUES: [i32; 6] = [100, 300, 300, 500, 900, 0];

// `cheapest_legal` looks for a piece to capture with in `PieceType` order, which finds the least
// valuable one only while these values never fall.
const _: () = assert!(
    VALUES[0] <= VALUES[1]
        && VALUES[1] <= VALUES[2]
        && VALUES[2] <= VALUES[3]
        && VALUES[3] <= VALUES[4]
);

#[inline]
#[must_use]
pub const fn value(pt: PieceType) -> i32 {
    VALUES[pt.index()]
}

/// Each of the 32 pieces can capture at most once, because it is taken out of the occupancy when it
/// does.
const MAX_CAPTURES: usize = 32;

/// The king is not here because [`cheapest_legal`] tries it before all of these, by a rule of its
/// own.
const RECAPTURERS: [PieceType; 5] = [
    PieceType::Pawn,
    PieceType::Knight,
    PieceType::Bishop,
    PieceType::Rook,
    PieceType::Queen,
];

#[cfg(feature = "counters")]
thread_local! {
    static READS: Cell<u64> = const { Cell::new(0) };
}

/// How many exchanges this thread has worked out, which a test compares with the counts kept where
/// they are asked for.
#[cfg(feature = "counters")]
#[must_use]
pub fn reads() -> u64 {
    READS.with(Cell::get)
}

/// Positive when the side to move comes out ahead, and zero for castling.
///
/// # Panics
///
/// If `m.from_sq()` is empty.
#[must_use]
pub fn see(board: &Board, m: Move) -> i32 {
    #[cfg(feature = "counters")]
    READS.with(|r| r.set(r.get() + 1));
    if m.is_castle() {
        return 0;
    }
    let to = m.to_sq();
    let from = m.from_sq();
    let mut side = board.side_to_move();
    let mover = board
        .piece_at(from)
        .expect("see: no piece on the from square")
        .piece_type();

    // Each piece that captures is taken out of `occ`, so that a slider standing behind it can
    // attack the square.
    let mut taken = [0i32; MAX_CAPTURES];
    let mut n = 1;
    let mut occ = board.occupied().without(from).with(to);

    // Only the first move can be en passant, quiet or a promotion to something other than a queen,
    // so it is handled here and not in the loop.
    let mut victim = board.piece_at(to).map_or(0, |p| value(p.piece_type()));
    let mut ep_victim = None;
    if m.is_en_passant() {
        let cap = Square::new(to.index() as u8 ^ 8);
        occ = occ.without(cap);
        victim = value(PieceType::Pawn);
        ep_victim = Some(cap);
    }
    let mut on_square = mover;
    taken[0] = victim;
    if let Some(p) = m.promotion_piece() {
        on_square = p.piece_type();
        taken[0] += value(on_square) - value(PieceType::Pawn);
    }

    // `occ` is already without the moving piece, so this finds a slider that stood behind it.
    let mut attackers = board.attackers_to(to, occ) & occ;
    let their_king = board.king_square(side.flip());
    let mut discovered = uncovers(board, side, their_king, from, to, occ)
        || ep_victim.is_some_and(|cap| uncovers(board, side, their_king, cap, to, occ));
    side = side.flip();

    // A king on the square ends the exchange: it captured legally, so nothing may take it.
    while on_square != PieceType::King {
        let Some((sq, pt)) = cheapest_legal(board, side, to, attackers, occ, discovered) else {
            break;
        };
        let mut gain = value(on_square);
        if pt == PieceType::Pawn && to.rank() == Rank::Eight.relative(side) {
            gain += value(PieceType::Queen) - value(PieceType::Pawn);
            on_square = PieceType::Queen;
        } else {
            on_square = pt;
        }
        taken[n] = gain;
        n += 1;
        if pt == PieceType::King {
            break;
        }
        occ = occ.without(sq);
        attackers = (attackers | revealed(board, to, occ, pt)) & occ;
        discovered = uncovers(board, side, board.king_square(side.flip()), sq, to, occ);
        side = side.flip();
    }

    // Work back from the last capture. After the first move, a side captures only if that gains
    // more than stopping does, so a reply is never worth less than zero.
    let mut reply = 0;
    for &g in taken[1..n].iter().rev() {
        reply = (g - reply).max(0);
    }
    taken[0] - reply
}

/// Whether [`see`] is at least `threshold`. It reads the same captures in the same order, but stops
/// as soon as the ones left cannot change the answer.
///
/// # Panics
///
/// If `m.from_sq()` is empty.
#[must_use]
pub fn see_ge(board: &Board, m: Move, threshold: i32) -> bool {
    #[cfg(feature = "counters")]
    READS.with(|r| r.set(r.get() + 1));
    if m.is_castle() {
        return threshold <= 0;
    }
    let to = m.to_sq();
    let from = m.from_sq();
    let mut side = board.side_to_move();
    let mover = board
        .piece_at(from)
        .expect("see: no piece on the from square")
        .piece_type();

    let mut taken = [0i32; MAX_CAPTURES];
    let mut n = 1;
    let mut occ = board.occupied().without(from).with(to);

    let mut victim = board.piece_at(to).map_or(0, |p| value(p.piece_type()));
    let mut ep_victim = None;
    if m.is_en_passant() {
        let cap = Square::new(to.index() as u8 ^ 8);
        occ = occ.without(cap);
        victim = value(PieceType::Pawn);
        ep_victim = Some(cap);
    }
    let mut on_square = mover;
    taken[0] = victim;
    if let Some(p) = m.promotion_piece() {
        on_square = p.piece_type();
        taken[0] += value(on_square) - value(PieceType::Pawn);
    }
    // A reply is never worth less than zero, so the move cannot win more than its first gain.
    if taken[0] < threshold {
        return false;
    }

    let mut attackers = board.attackers_to(to, occ) & occ;
    let their_king = board.king_square(side.flip());
    let mut discovered = uncovers(board, side, their_king, from, to, occ)
        || ep_victim.is_some_and(|cap| uncovers(board, side, their_king, cap, to, occ));
    side = side.flip();

    while on_square != PieceType::King {
        let Some((sq, pt)) = cheapest_legal(board, side, to, attackers, occ, discovered) else {
            break;
        };
        let mut gain = value(on_square);
        if pt == PieceType::Pawn && to.rank() == Rank::Eight.relative(side) {
            gain += value(PieceType::Queen) - value(PieceType::Pawn);
            on_square = PieceType::Queen;
        } else {
            on_square = pt;
        }
        taken[n] = gain;
        n += 1;
        if pt == PieceType::King {
            break;
        }
        let (low, high) = bounds(&taken[..n]);
        if low >= threshold {
            return true;
        }
        if high < threshold {
            return false;
        }
        occ = occ.without(sq);
        attackers = (attackers | revealed(board, to, occ, pt)) & occ;
        discovered = uncovers(board, side, board.king_square(side.flip()), sq, to, occ);
        side = side.flip();
    }

    let mut reply = 0;
    for &g in taken[1..n].iter().rev() {
        reply = (g - reply).max(0);
    }
    taken[0] - reply >= threshold
}

/// The least and the most that the exchange can be worth after the captures in `gains`. The next
/// reply may be worth anything from zero up, and both ends of that range are carried back through
/// the steps [`see`] takes.
fn bounds(gains: &[i32]) -> (i32, i32) {
    let (mut low, mut high) = (0, i32::MAX);
    for &g in gains[1..].iter().rev() {
        (low, high) = ((g - high).max(0), (g - low).max(0));
    }
    (gains[0] - high, gains[0] - low)
}

/// `discovered` says that the last piece to move opened a line onto this side's king from another
/// square. Only the king may capture then, because no other capture on `to` answers that check.
fn cheapest_legal(
    board: &Board,
    side: Colour,
    to: Square,
    attackers: Bitboard,
    occ: Bitboard,
    discovered: bool,
) -> Option<(Square, PieceType)> {
    let own = attackers & board.by_colour(side);
    if own.is_empty() {
        return None;
    }
    let king = board.king_square(side);
    if own.contains(king) && king_may_take(board, side, king, to, attackers, occ) {
        return Some((king, PieceType::King));
    }
    if discovered {
        return None;
    }
    for pt in RECAPTURERS {
        for sq in own & board.by_type(pt) {
            if !pinned(board, side, king, sq, to, occ) {
                return Some((sq, pt));
            }
        }
    }
    None
}

/// A piece is pinned when it stands alone between its king and an enemy slider. It may still
/// capture on `to` when `to` is on the same line.
fn pinned(
    board: &Board,
    side: Colour,
    king: Square,
    piece: Square,
    to: Square,
    occ: Bitboard,
) -> bool {
    let line = attacks::ray(king, piece);
    if line.is_empty() || line.contains(to) {
        return false;
    }
    if (attacks::between(king, piece) & occ).any() {
        return false;
    }
    sliders_along(board, side.flip(), piece, king, occ).any()
}

/// The king may capture only if nothing attacks the square, and that includes a slider that reaches
/// it only once the king has left its own square.
fn king_may_take(
    board: &Board,
    side: Colour,
    king: Square,
    to: Square,
    attackers: Bitboard,
    occ: Bitboard,
) -> bool {
    let them = side.flip();
    if (attackers & board.by_colour(them)).any() {
        return false;
    }
    sliders_along(board, them, to, king, occ.without(king)).is_empty()
}

/// Whether emptying `vacated` lets one of `side`'s sliders attack `their_king`. The piece now on
/// `to` is left out, because capturing it answers its check.
fn uncovers(
    board: &Board,
    side: Colour,
    their_king: Square,
    vacated: Square,
    to: Square,
    occ: Bitboard,
) -> bool {
    sliders_along(board, side, their_king, vacated, occ)
        .without(to)
        .any()
}

/// The sliders of `c` that attack `a` along the line through `b`, from either direction. There are
/// none when the two squares share no line.
fn sliders_along(board: &Board, c: Colour, a: Square, b: Square, occ: Bitboard) -> Bitboard {
    let line = attacks::ray(a, b);
    if line.is_empty() {
        return Bitboard::EMPTY;
    }
    let queens = board.pieces(c, PieceType::Queen);
    let (seen, set) = if a.file() == b.file() || a.rank() == b.rank() {
        (
            attacks::rook_attacks(a, occ),
            board.pieces(c, PieceType::Rook) | queens,
        )
    } else {
        (
            attacks::bishop_attacks(a, occ),
            board.pieces(c, PieceType::Bishop) | queens,
        )
    };
    seen & line & set & occ
}

/// The sliders behind a piece of type `pt` that has just captured. A knight opens no line onto
/// `to`, and a king's capture has already ended the exchange.
fn revealed(board: &Board, to: Square, occ: Bitboard, pt: PieceType) -> Bitboard {
    let queens = board.by_type(PieceType::Queen);
    let mut out = Bitboard::EMPTY;
    if matches!(pt, PieceType::Pawn | PieceType::Bishop | PieceType::Queen) {
        out |= attacks::bishop_attacks(to, occ) & (board.by_type(PieceType::Bishop) | queens);
    }
    if matches!(pt, PieceType::Rook | PieceType::Queen) {
        out |= attacks::rook_attacks(to, occ) & (board.by_type(PieceType::Rook) | queens);
    }
    out
}
