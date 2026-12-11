// SPDX-License-Identifier: GPL-3.0-or-later

//! One signed score per move given a move made earlier on the path, each keyed by its coloured
//! piece and destination, and the earlier one by whether it captured and whether its mover was in
//! check too; every offset reads the one table.

use cadence_core::position::Board;
use cadence_core::{Move, Piece, Square};

use crate::history::{HISTORY_MAX, apply};

/// Twelve coloured pieces by sixty-four destinations: a move's column.
pub const PIECE_TO: usize = 12 * 64;

/// A frame's range: the earlier move's piece and destination, for a quiet move and a capture, each
/// made in check and out of it, whose replies differ.
pub const CONTEXTS: usize = 4 * PIECE_TO;

/// Plies back from the node. The colours alternate, so the two offsets never share an entry.
pub const OFFSETS: [usize; 2] = [1, 2];

/// The move made at a ply as its [`frame`], or `None` for a null move and a ply nothing wrote.
pub type Frame = Option<u16>;

/// Read before the move is made: a promotion's piece is the pawn, castling's the king.
///
/// # Panics
///
/// If the move's origin is empty.
#[must_use]
pub fn piece_to(board: &Board, m: Move) -> usize {
    let Some(piece) = board.piece_at(m.from_sq()) else {
        panic!("no piece on {}", m.from_sq());
    };
    piece_to_index(piece, m.to_sq())
}

/// A coloured piece and a destination as one index, below [`PIECE_TO`].
#[inline]
#[must_use]
pub fn piece_to_index(piece: Piece, to: Square) -> usize {
    piece.index() * 64 + to.index()
}

/// The move's [`piece_to`], moved a [`PIECE_TO`] on where it captures and two more where its mover
/// is in check, so the replies to each kind read rows of their own.
///
/// # Panics
///
/// If the move's origin is empty.
#[must_use]
pub fn frame(board: &Board, m: Move) -> Frame {
    let kind = usize::from(m.is_capture()) + 2 * usize::from(board.in_check());
    Some((piece_to(board, m) + PIECE_TO * kind) as u16)
}

/// Every frame below `ply` was written on the current path, so only one above the root is absent.
#[must_use]
pub fn context(frames: &[Frame], ply: usize, offset: usize) -> Frame {
    if ply >= offset {
        frames[ply - offset]
    } else {
        None
    }
}

/// On the heap, at 4,718,592 bytes: `Search` is returned by value.
pub struct ContinuationHistory {
    rows: Box<[i16]>,
}

// The cap makes the narrowing in `update` lossless.
const _: () = assert!(HISTORY_MAX <= i16::MAX as i32);

impl ContinuationHistory {
    #[must_use]
    pub fn new() -> ContinuationHistory {
        ContinuationHistory {
            rows: vec![0; CONTEXTS * PIECE_TO].into_boxed_slice(),
        }
    }

    /// Called where the butterfly is cleared, so the tables share one lifetime.
    pub fn clear(&mut self) {
        self.rows.fill(0);
    }

    /// For the gates: whether every entry reads as a new table's.
    #[cfg(feature = "counters")]
    #[must_use]
    pub fn is_clear(&self) -> bool {
        self.rows.iter().all(|&v| v == 0)
    }

    /// Indexed by a move's [`piece_to`].
    #[must_use]
    pub fn row(&self, context: u16) -> &[i16] {
        let start = usize::from(context) * PIECE_TO;
        &self.rows[start..start + PIECE_TO]
    }

    /// The butterfly's update, widened for [`apply`] and narrowed on store.
    pub fn update(&mut self, context: u16, piece_to: usize, bonus: i32) {
        let entry = &mut self.rows[usize::from(context) * PIECE_TO + piece_to];
        *entry = apply(i32::from(*entry), bonus) as i16;
    }
}

impl Default for ContinuationHistory {
    fn default() -> ContinuationHistory {
        ContinuationHistory::new()
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    /// An update's narrowing to `i16` is lossless for any entry and bonus.
    #[kani::proof]
    fn an_update_narrows_without_loss() {
        let (entry, b): (i16, i32) = (kani::any(), kani::any());
        let mut table = ContinuationHistory {
            rows: vec![entry; 1].into_boxed_slice(),
        };
        table.update(0, 0, b);
        assert!(i32::from(table.rows[0]) == apply(i32::from(entry), b));
    }

    /// Every coloured piece and destination index below `PIECE_TO`, and every kind's frame past it
    /// below `CONTEXTS`, which a frame's `u16` holds.
    #[kani::proof]
    fn every_piece_and_square_index_inside_the_table() {
        let piece = Piece::ALL[usize::from(kani::any::<u8>() % 12)];
        let to: u8 = kani::any();
        kani::assume(to < 64);
        let index = piece_to_index(piece, Square::new(to));
        assert!(index < PIECE_TO && index + 3 * PIECE_TO < CONTEXTS);
        assert!(u16::try_from(index + 3 * PIECE_TO).is_ok());
    }
}
