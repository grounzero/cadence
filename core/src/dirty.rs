// SPDX-License-Identifier: GPL-3.0-or-later

use crate::types::{OptSquare, Piece, Square};
use core::mem::{align_of, size_of};

pub const MAX_DIRTY: usize = 4;

/// Reached by a capture that promotes: the captured piece and the pawn leave, and the new piece
/// arrives. That leaves one of the `MAX_DIRTY` slots spare.
pub const MAX_DIRTY_REACHABLE: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DirtyPiece {
    pub piece: Piece,
    pub from: OptSquare,
    pub to: OptSquare,
}

impl DirtyPiece {
    #[inline]
    #[must_use]
    pub const fn moved(piece: Piece, from: Square, to: Square) -> DirtyPiece {
        DirtyPiece {
            piece,
            from: OptSquare::some(from),
            to: OptSquare::some(to),
        }
    }

    /// For a captured piece, and for a pawn that promotes, because the piece that arrives is a
    /// different one.
    #[inline]
    #[must_use]
    pub const fn removed(piece: Piece, from: Square) -> DirtyPiece {
        DirtyPiece {
            piece,
            from: OptSquare::some(from),
            to: OptSquare::NONE,
        }
    }

    #[inline]
    #[must_use]
    pub const fn added(piece: Piece, to: Square) -> DirtyPiece {
        DirtyPiece {
            piece,
            from: OptSquare::NONE,
            to: OptSquare::some(to),
        }
    }
}

/// What a move changed on the board. Take off every `from` before putting on any `to`: in a
/// Chess960 castle one square can be both, and would otherwise hold two pieces for a moment.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DirtyPieces {
    entries: [DirtyPiece; MAX_DIRTY],
    len: u8,
}

impl DirtyPieces {
    pub const EMPTY: DirtyPieces = DirtyPieces {
        entries: [DirtyPiece {
            piece: Piece::WPawn,
            from: OptSquare::NONE,
            to: OptSquare::NONE,
        }; MAX_DIRTY],
        len: 0,
    };

    /// # Panics
    ///
    /// If it already holds `MAX_DIRTY` entries. The index is checked and never masked, because a
    /// masked one would overwrite another entry without anyone noticing.
    #[inline]
    pub fn push(&mut self, entry: DirtyPiece) {
        self.entries[usize::from(self.len)] = entry;
        self.len += 1;
    }

    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        usize::from(self.len)
    }

    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// In the order the move recorded them, which is not the order to apply them in: see
    /// [`DirtyPieces`].
    #[inline]
    #[must_use]
    pub fn as_slice(&self) -> &[DirtyPiece] {
        &self.entries[..usize::from(self.len)]
    }
}

// At most 16 bytes, so that `make_move` returns it in registers on both x86-64 and 64-bit ARM.
const _: () = assert!(size_of::<DirtyPiece>() == 3);
const _: () = assert!(align_of::<DirtyPiece>() == 1);
const _: () = assert!(size_of::<DirtyPieces>() == 13);
const _: () = assert!(align_of::<DirtyPieces>() == 1);
const _: () = assert!(size_of::<DirtyPieces>() <= 16);
const _: () = assert!(MAX_DIRTY_REACHABLE <= MAX_DIRTY);
