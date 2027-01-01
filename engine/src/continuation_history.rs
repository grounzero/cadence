// SPDX-License-Identifier: GPL-3.0-or-later

//! Scores a quiet move by how well it has done after the move one ply earlier and after the move
//! two plies earlier. A move is known here only by its coloured piece and its destination square.

use cadence_core::position::Board;
use cadence_core::{Move, Piece, Square};

use crate::history::apply;

/// One index for each coloured piece and each square it can move to.
pub const PIECE_TO: usize = 12 * 64;

/// How many plies back each lookup goes. Both can share one table because the colours alternate:
/// the move one ply back is the opponent's and the move two back is the mover's own, so they never
/// use the same entry.
pub const OFFSETS: [usize; 2] = [1, 2];

/// The move made at a ply, as its [`piece_to`]. It is `None` for a null move and for a ply where no
/// move has been made yet.
pub type Frame = Option<u16>;

/// Must be called before the move is made, while the piece is still on its starting square. A
/// promotion counts as a pawn move and castling as a king move.
///
/// # Panics
///
/// If the move's starting square is empty.
#[must_use]
pub fn piece_to(board: &Board, m: Move) -> usize {
    let Some(piece) = board.piece_at(m.from_sq()) else {
        panic!("no piece on {}", m.from_sq());
    };
    piece_to_index(piece, m.to_sq())
}

/// Always below [`PIECE_TO`].
#[inline]
#[must_use]
pub fn piece_to_index(piece: Piece, to: Square) -> usize {
    piece.index() * 64 + to.index()
}

/// # Panics
///
/// If the move's starting square is empty.
#[must_use]
pub fn frame(board: &Board, m: Move) -> Frame {
    Some(piece_to(board, m) as u16)
}

/// `None` where `offset` reaches back past the root or to a null move. Every earlier ply holds the
/// current line's move, because the search writes a ply's frame each time it makes a move there.
#[must_use]
pub fn context(frames: &[Frame], ply: usize, offset: usize) -> Frame {
    if ply >= offset {
        frames[ply - offset]
    } else {
        None
    }
}

const SCORES: usize = PIECE_TO * PIECE_TO;

/// Where the table may start, in bytes: on Linux where a huge page does, so that the processor needs
/// one address translation for the whole table and not one for every 4 KiB. No other system is asked
/// for huge pages, so there a cache line is enough.
const BOUNDARY: usize = if cfg!(target_os = "linux") {
    cadence_unsafe::HUGE_PAGE
} else {
    64
};

/// Kept on the heap because it is over a megabyte, and `Search`, which holds it, is returned by
/// value.
pub struct ContinuationHistory {
    /// Longer than the table, so that a boundary for it to start on always lies inside.
    memory: Box<[i16]>,
    start: usize,
}

impl ContinuationHistory {
    #[must_use]
    pub fn new() -> ContinuationHistory {
        let step = BOUNDARY / size_of::<i16>();
        // Rounded up, because the kernel gives a huge page only where the whole of it may be used.
        let whole = SCORES.next_multiple_of(step);
        let mut memory = vec![0_i16; whole + step].into_boxed_slice();
        let start = memory.as_ptr().addr().wrapping_neg() % BOUNDARY / size_of::<i16>();
        cadence_unsafe::ask_for_huge_pages(&mut memory[start..start + whole]);
        ContinuationHistory { memory, start }
    }

    fn scores(&self) -> &[i16] {
        &self.memory[self.start..self.start + SCORES]
    }

    fn scores_mut(&mut self) -> &mut [i16] {
        &mut self.memory[self.start..self.start + SCORES]
    }

    /// Must be cleared wherever the butterfly history is, so that both hold scores from the same
    /// searches.
    pub fn clear(&mut self) {
        self.scores_mut().fill(0);
    }

    #[cfg(feature = "counters")]
    #[must_use]
    pub fn is_clear(&self) -> bool {
        self.scores().iter().all(|&v| v == 0)
    }

    /// The row is indexed by the later move's [`piece_to`].
    #[must_use]
    pub fn row(&self, context: u16) -> &[i16] {
        let start = usize::from(context) * PIECE_TO;
        &self.scores()[start..start + PIECE_TO]
    }

    /// Uses the butterfly history's own update, which keeps both on one scale, so the move picker
    /// can add their scores.
    pub fn update(&mut self, context: u16, piece_to: usize, bonus: i32) {
        let entry = &mut self.scores_mut()[usize::from(context) * PIECE_TO + piece_to];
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

    #[kani::proof]
    fn an_update_narrows_without_loss() {
        let (entry, b): (i16, i32) = (kani::any(), kani::any());
        let updated = apply(i32::from(entry), b);
        assert!(i32::from(updated as i16) == updated);
    }

    /// A frame stores the index as a `u16`, so it must fit that as well.
    /// The tests leave this to the proof.
    #[kani::proof]
    fn every_piece_and_square_index_inside_the_table() {
        let piece = Piece::ALL[usize::from(kani::any::<u8>() % 12)];
        let to: u8 = kani::any();
        kani::assume(to < 64);
        let index = piece_to_index(piece, Square::new(to));
        assert!(index < PIECE_TO && u16::try_from(index).is_ok());
    }
}
