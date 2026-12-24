// SPDX-License-Identifier: GPL-3.0-or-later

//! The draws that follow from the position and the moves before it: a repetition, one that a single
//! move can reach, and too little material to mate.

use super::Board;
use crate::attacks;
use crate::bitboard::Bitboard;
use crate::cycles;
use crate::types::PieceType;

impl Board {
    /// One earlier occurrence is enough when it lies inside the search. A position seen only in the
    /// game itself must have occurred twice there, which makes three with this one.
    #[must_use]
    pub fn is_repetition(&self) -> bool {
        let cur = self.key();
        let root = self.history.len();
        let current = root + self.ply as usize;

        // No position from before a capture or a pawn move can come back, and one from before a
        // null move does not count.
        let bound = core::cmp::min(self.state().halfmove as usize, self.plies_from_null());

        let mut before_root = 0u32;
        // An odd number of plies back the other side was to move, so those positions can never
        // match.
        let mut d = 2;
        while d <= bound && d <= current {
            let i = current - d;
            if self.key_at(i) == cur {
                if i >= root {
                    return true;
                }
                before_root += 1;
                if before_root == 2 {
                    return true;
                }
            }
            d += 2;
        }
        false
    }

    /// Whether one move from here can reach a position that [`Board::is_repetition`] would call a
    /// draw: one from earlier in the search, or one that the game itself has already had twice.
    #[must_use]
    pub fn has_upcoming_repetition(&self) -> bool {
        let cur = self.key();
        let root = self.history.len();
        let current = root + self.ply as usize;
        // The move that gets there adds one to both counts and one to every distance, so the limit
        // falls on the same position.
        let bound = core::cmp::min(self.state().halfmove as usize, self.plies_from_null());
        let occupied = self.occupied();
        // Only the opponent's move separates this position from the one before it, so the nearest
        // that a move by this side can return to is three plies back.
        let mut d = 3;
        while d <= bound && d <= current {
            let i = current - d;
            if let Some((piece, a, b)) = cycles::find(cur ^ self.key_at(i)) {
                let at_a = occupied.contains(a);
                if at_a != occupied.contains(b)
                    && (attacks::between(a, b) & occupied).is_empty()
                    && piece.colour() == self.stm
                    && self.piece_at(if at_a { a } else { b }) == Some(piece)
                    && (i >= root || self.occurs_before(i, current.saturating_sub(bound)))
                {
                    return true;
                }
            }
            d += 2;
        }
        false
    }

    /// Looks no further back than `floor`, because no position from before it can count as a
    /// repetition.
    fn occurs_before(&self, i: usize, floor: usize) -> bool {
        let key = self.key_at(i);
        let mut j = i;
        while j >= floor + 2 {
            j -= 2;
            if self.key_at(j) == key {
                return true;
            }
        }
        false
    }

    /// Knight against knight and bishop against knight are not draws here, because a mate is
    /// possible even though neither side can force it.
    #[must_use]
    pub fn is_insufficient_material(&self) -> bool {
        const DARK: Bitboard = Bitboard(0xAA55_AA55_AA55_AA55);
        let others = self.occupied() & !self.by_type(PieceType::King);
        if others.count() <= 1 {
            let minors = self.by_type(PieceType::Knight) | self.by_type(PieceType::Bishop);
            return (others & !minors).is_empty();
        }
        let bishops = self.by_type(PieceType::Bishop);
        bishops == others && ((bishops & DARK).is_empty() || (bishops & !DARK).is_empty())
    }

    /// The game's positions and then the search's, as one list with the oldest first. The search's
    /// part begins at `history.len()`.
    #[inline]
    fn key_at(&self, i: usize) -> u64 {
        let h = self.history.len();
        if i < h {
            self.history[i]
        } else {
            self.states[i - h].key
        }
    }
}
