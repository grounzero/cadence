// SPDX-License-Identifier: GPL-3.0-or-later

//! The random numbers that are combined into the key of a position. They are made at compile time
//! from a fixed seed, so that every build has the same ones.

use crate::castling::CastlingRights;
use crate::random::splitmix64;
use crate::types::{File, Piece, Square};

/// Changing this changes every key, which makes any saved file that holds keys useless.
const SEED: u64 = 0x00CA_DE7C_E5EE_D002;

/// The numbers are drawn in this order, so drawing any of them earlier or later changes the keys.
struct Tables {
    piece: [[u64; 64]; 12],
    side: u64,
    castling: [u64; 16],
    ep: [u64; 8],
    rook: [[u64; 8]; 4],
}

const fn build() -> Tables {
    let mut state = SEED;
    let mut piece = [[0u64; 64]; 12];
    let mut p = 0;
    while p < 12 {
        let mut sq = 0;
        while sq < 64 {
            let (k, s) = splitmix64(state);
            piece[p][sq] = k;
            state = s;
            sq += 1;
        }
        p += 1;
    }
    let (side, s) = splitmix64(state);
    state = s;
    let mut castling = [0u64; 16];
    let mut i = 0;
    while i < 16 {
        let (k, s) = splitmix64(state);
        castling[i] = k;
        state = s;
        i += 1;
    }
    let mut ep = [0u64; 8];
    let mut i = 0;
    while i < 8 {
        let (k, s) = splitmix64(state);
        ep[i] = k;
        state = s;
        i += 1;
    }
    let mut rook = [[0u64; 8]; 4];
    let mut i = 0;
    while i < 4 {
        // Even indices are the king side, as `castling::ci` numbers them, where the standard rook
        // stands on the h file.
        let standard = if i % 2 == 0 { 7 } else { 0 };
        let mut file = 0;
        while file < 8 {
            let (k, s) = splitmix64(state);
            rook[i][file] = if file == standard { 0 } else { k };
            state = s;
            file += 1;
        }
        i += 1;
    }
    Tables {
        piece,
        side,
        castling,
        ep,
        rook,
    }
}

static TABLES: Tables = build();

/// For `cycles`, which builds a table from these keys at compile time, when [`piece`] and [`side`]
/// cannot be called.
#[must_use]
pub(crate) const fn piece_and_side_keys() -> ([[u64; 64]; 12], u64) {
    let tables = build();
    (tables.piece, tables.side)
}

#[inline]
#[must_use]
pub fn piece(piece: Piece, sq: Square) -> u64 {
    TABLES.piece[piece.index()][sq.index()]
}

/// Part of the key when Black is to move.
#[inline]
#[must_use]
pub fn side() -> u64 {
    TABLES.side
}

/// There is one number for each set of rights and not one for each right, so losing a right means
/// replacing the whole number.
#[inline]
#[must_use]
pub fn castling(rights: CastlingRights) -> u64 {
    TABLES.castling[rights.zobrist_index()]
}

/// `right` is numbered as `castling::ci` numbers the rights. The result is 0 for a rook on its
/// standard file, so the key of a standard position takes nothing from here.
#[inline]
#[must_use]
pub fn castling_rook(right: usize, file: File) -> u64 {
    TABLES.rook[right][file.index()]
}

/// Part of the key only when an en passant capture is legal.
#[inline]
#[must_use]
pub fn ep(file: File) -> u64 {
    TABLES.ep[file.index()]
}
