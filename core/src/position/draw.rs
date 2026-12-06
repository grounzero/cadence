// SPDX-License-Identifier: GPL-3.0-or-later

//! The draws a position can claim by itself: repetition, an upcoming one, and too little material to mate.

use super::Board;
use crate::attacks;
use crate::bitboard::Bitboard;
use crate::cycles;
use crate::types::PieceType;

impl Board {
    /// Twofold inside the search tree, threefold against the game history.
    #[must_use]
    pub fn is_repetition(&self) -> bool {
        let cur = self.key();
        let root = self.history.len();
        let current = root + self.ply as usize;

        // Nothing before an irreversible move recurs, and nothing across a null move counts.
        let bound = core::cmp::min(self.state().halfmove as usize, self.plies_from_null());

        let mut before_root = 0u32;
        // The side to move is in the key, so odd distances never match.
        let mut d = 2;
        while d <= bound && d <= current {
            let i = current - d;
            if self.key_at(i) == cur {
                if i >= root {
                    return true; // twofold inside the tree
                }
                before_root += 1;
                if before_root == 2 {
                    return true; // this one and two before the root: threefold
                }
            }
            d += 2;
        }
        false
    }

    /// Whether one reversible move from here reaches a position [`Board::is_repetition`] would call
    /// a draw: one earlier in the search, or one the game has already repeated before the root.
    #[must_use]
    pub fn has_upcoming_repetition(&self) -> bool {
        let cur = self.key();
        let root = self.history.len();
        let current = root + self.ply as usize;
        // The move adds a ply to both counts, so the scan from where it leads ends here too.
        let bound = core::cmp::min(self.state().halfmove as usize, self.plies_from_null());
        let occupied = self.occupied();
        // One ply back the other side moved, so the nearest position a move of ours returns to is
        // three plies back.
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

    /// Whether the position at `i` occurred at an earlier index no lower than `floor`.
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

    /// KN v KN and KB v KN are not dead: a mate exists, though neither side can force it.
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

    /// The only code that knows the sequence is two containers.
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
