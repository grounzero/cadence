// SPDX-License-Identifier: GPL-3.0-or-later

//! The squares a piece attacks from a given square. Nothing here looks at a position, so the caller
//! passes the occupied squares and takes its own pieces out of the answer.

use crate::bitboard::Bitboard;
use crate::magic::{self, BISHOP_DIRS, ROOK_DIRS};
use crate::types::{Colour, Square};

const fn knight_from(bb: Bitboard) -> u64 {
    let ns = bb.north().north().0 | bb.south().south().0;
    let ew = bb.east().east().0 | bb.west().west().0;
    Bitboard(ns).east().0 | Bitboard(ns).west().0 | Bitboard(ew).north().0 | Bitboard(ew).south().0
}

const fn king_from(bb: Bitboard) -> u64 {
    let ew = bb.east().0 | bb.west().0;
    let row = Bitboard(ew | bb.0);
    ew | row.north().0 | row.south().0
}

/// A flag and not a function pointer, because a `const fn` cannot call through one.
const fn build_leapers(knight: bool) -> [u64; 64] {
    let mut out = [0u64; 64];
    let mut sq = 0;
    while sq < 64 {
        let bb = Bitboard(1u64 << sq);
        out[sq] = if knight {
            knight_from(bb)
        } else {
            king_from(bb)
        };
        sq += 1;
    }
    out
}

static KNIGHT: [u64; 64] = build_leapers(true);
static KING: [u64; 64] = build_leapers(false);

const fn build_pawns() -> [[u64; 64]; 2] {
    let mut out = [[0u64; 64]; 2];
    let mut sq = 0;
    while sq < 64 {
        let bb = Bitboard(1u64 << sq);
        out[0][sq] = bb.north_east().0 | bb.north_west().0;
        out[1][sq] = bb.south_east().0 | bb.south_west().0;
        sq += 1;
    }
    out
}

static PAWN: [[u64; 64]; 2] = build_pawns();

#[inline]
#[must_use]
pub fn knight_attacks(sq: Square) -> Bitboard {
    Bitboard(KNIGHT[sq.index()])
}

#[inline]
#[must_use]
pub fn king_attacks(sq: Square) -> Bitboard {
    Bitboard(KING[sq.index()])
}

/// The squares a pawn captures on, not those it pushes to. A pawn on its last rank has none.
#[inline]
#[must_use]
pub fn pawn_attacks(c: Colour, sq: Square) -> Bitboard {
    Bitboard(PAWN[c.index()][sq.index()])
}

#[inline]
#[must_use]
pub fn pawn_attacks_bb(c: Colour, pawns: Bitboard) -> Bitboard {
    match c {
        Colour::White => pawns.north_east() | pawns.north_west(),
        Colour::Black => pawns.south_east() | pawns.south_west(),
    }
}

/// Includes the first piece met in each direction, whichever side it belongs to.
#[inline]
#[must_use]
pub fn rook_attacks(sq: Square, occ: Bitboard) -> Bitboard {
    magic::rook_attacks(sq, occ)
}

/// Includes the first piece met in each direction, whichever side it belongs to.
#[inline]
#[must_use]
pub fn bishop_attacks(sq: Square, occ: Bitboard) -> Bitboard {
    magic::bishop_attacks(sq, occ)
}

#[inline]
#[must_use]
pub fn queen_attacks(sq: Square, occ: Bitboard) -> Bitboard {
    rook_attacks(sq, occ) | bishop_attacks(sq, occ)
}

/// Two squares share a line if a rook or a bishop on one attacks the other on an empty board.
#[expect(
    clippy::large_stack_arrays,
    reason = "this runs only at compile time, so the arrays end up in the binary, not on a stack"
)]
const fn build_lines() -> ([[u64; 64]; 64], [[u64; 64]; 64]) {
    let mut rays = [[0u64; 64]; 2];
    let mut sq = 0;
    while sq < 64 {
        rays[0][sq] = magic::slow_attacks(sq as u8, 0, &ROOK_DIRS);
        rays[1][sq] = magic::slow_attacks(sq as u8, 0, &BISHOP_DIRS);
        sq += 1;
    }

    let mut between = [[0u64; 64]; 64];
    let mut ray = [[0u64; 64]; 64];
    let mut a = 0;
    while a < 64 {
        let mut b = 0;
        while b < 64 {
            let bit_a = 1u64 << a;
            let bit_b = 1u64 << b;
            let mut d = 0;
            while d < 2 {
                if a != b && rays[d][a] & bit_b != 0 {
                    let dirs = if d == 0 { &ROOK_DIRS } else { &BISHOP_DIRS };
                    between[a][b] = magic::slow_attacks(a as u8, bit_b, dirs)
                        & magic::slow_attacks(b as u8, bit_a, dirs);
                    ray[a][b] = (rays[d][a] & rays[d][b]) | bit_a | bit_b;
                }
                d += 1;
            }
            b += 1;
        }
        a += 1;
    }
    (between, ray)
}

static LINES: ([[u64; 64]; 64], [[u64; 64]; 64]) = build_lines();

/// The squares strictly between the two. Empty if they share no line.
#[inline]
#[must_use]
pub fn between(a: Square, b: Square) -> Bitboard {
    Bitboard(LINES.0[a.index()][b.index()])
}

/// The whole line through both squares, from edge to edge. Empty if they share no line.
#[inline]
#[must_use]
pub fn ray(a: Square, b: Square) -> Bitboard {
    Bitboard(LINES.1[a.index()][b.index()])
}

#[inline]
#[must_use]
pub fn aligned(a: Square, b: Square, c: Square) -> bool {
    ray(a, b).contains(c)
}
