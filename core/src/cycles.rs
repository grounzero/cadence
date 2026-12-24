// SPDX-License-Identifier: GPL-3.0-or-later

//! Tells whether two positions are one move apart by looking up the difference between their keys.
//! The table holds every move that can be undone, which no pawn move can, so no moves have to be
//! generated.

use crate::types::{Piece, Square};
use crate::zobrist;

/// More than twice the moves, because each has only two slots it can go in and a fuller table may
/// never settle. It is a power of two because a slot is found with a bit mask.
const SLOTS: usize = 8192;

/// Every pair of squares that a piece other than a pawn can move between on an empty board, counted
/// once for each kind of piece and each colour.
const MOVES: usize = 3_668;

struct Table {
    /// 0 marks an empty slot, which is safe because every move changes the key.
    keys: [u64; SLOTS],
    /// The piece's index in `Piece::ALL`, then its two squares, the lower first.
    moves: [(u8, u8, u8); SLOTS],
}

const fn first(key: u64) -> usize {
    (key as usize) & (SLOTS - 1)
}

const fn second(key: u64) -> usize {
    ((key >> 16) as usize) & (SLOTS - 1)
}

const fn joins(kind: usize, a: usize, b: usize) -> bool {
    let df = (a % 8).abs_diff(b % 8);
    let dr = (a / 8).abs_diff(b / 8);
    match kind {
        1 => (df == 1 && dr == 2) || (df == 2 && dr == 1),
        2 => df == dr,
        3 => df == 0 || dr == 0,
        4 => df == dr || df == 0 || dr == 0,
        5 => df <= 1 && dr <= 1,
        _ => false,
    }
}

#[allow(
    clippy::large_stack_arrays,
    reason = "this runs only at compile time, so the arrays end up in the binary, not on a stack"
)]
const fn build() -> Table {
    let (pieces, side) = zobrist::piece_and_side_keys();
    let mut table = Table {
        keys: [0; SLOTS],
        moves: [(0, 0, 0); SLOTS],
    };
    let mut count = 0;
    let mut piece = 0;
    while piece < 12 {
        let mut a = 0;
        while a < 64 {
            let mut b = a + 1;
            while b < 64 {
                if joins(piece % 6, a, b) {
                    let mut key = pieces[piece][a] ^ pieces[piece][b] ^ side;
                    assert!(key != 0, "a move that leaves the key unchanged");
                    let mut mv = (piece as u8, a as u8, b as u8);
                    let mut slot = first(key);
                    let mut steps = 0;
                    // A move put into a full slot pushes out the one already there, which goes to
                    // its own other slot, and so on until one lands in an empty slot.
                    loop {
                        let (k, m) = (table.keys[slot], table.moves[slot]);
                        table.keys[slot] = key;
                        table.moves[slot] = mv;
                        if k == 0 {
                            break;
                        }
                        (key, mv) = (k, m);
                        slot = if slot == first(key) {
                            second(key)
                        } else {
                            first(key)
                        };
                        steps += 1;
                        assert!(steps < SLOTS, "the moves do not settle in the table");
                    }
                    count += 1;
                }
                b += 1;
            }
            a += 1;
        }
        piece += 1;
    }
    assert!(count == MOVES, "the reversible moves are miscounted");
    table
}

#[allow(long_running_const_eval)]
static TABLE: Table = build();

/// The piece and the two squares of the move that changes a key by `change`. The table is built for
/// an empty board, so the caller must check which square the piece is on and that nothing stands
/// between them.
#[inline]
#[must_use]
pub fn find(change: u64) -> Option<(Piece, Square, Square)> {
    let mut slot = first(change);
    if TABLE.keys[slot] != change {
        slot = second(change);
        if TABLE.keys[slot] != change {
            return None;
        }
    }
    let (piece, a, b) = TABLE.moves[slot];
    Some((
        Piece::ALL[usize::from(piece)],
        Square::new(a),
        Square::new(b),
    ))
}
