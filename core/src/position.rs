// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bitboard::Bitboard;
use crate::castling::{CastlingLayout, CastlingRights};
use crate::types::{Colour, OptSquare, Piece, PieceType, Square};
use crate::zobrist;
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;
use core::mem::{align_of, size_of};

mod checks;
mod draw;
mod make;

/// The irreversible state, one per ply, so `unmake_move` only decrements a cursor.
#[derive(Clone, Copy)]
pub struct StateInfo {
    pub key: u64,
    pub pawn_key: u64,
    pub rights: CastlingRights,
    /// Set after every double push; the key mixes it in only when a capture is possible.
    pub ep: OptSquare,
    pub halfmove: u8,
    /// The piece the move took, en passant or not, which unmake puts back.
    pub captured: Option<Piece>,
    /// Bounds the repetition scan: a position across a null move is not a repetition even when the
    /// keys agree.
    pub plies_from_null: u16,
    pub checkers: Bitboard,
    /// Either colour: `c`'s own are pinned, the other side's are discovered-check candidates.
    pub blockers: [Bitboard; 2],
    pub pinners: [Bitboard; 2],
}

impl StateInfo {
    /// `OptSquare` has no `Default`, by design, so the stack starts from this.
    pub const EMPTY: StateInfo = StateInfo {
        key: 0,
        pawn_key: 0,
        rights: CastlingRights::NONE,
        ep: OptSquare::NONE,
        halfmove: 0,
        captured: None,
        plies_from_null: 0,
        checkers: Bitboard::EMPTY,
        blockers: [Bitboard::EMPTY; 2],
        pinners: [Bitboard::EMPTY; 2],
    };
}

// --- layout guards --------------------------------------------------------
// One 64-byte cache line: `state()` is on the hottest path.
const _: () = assert!(size_of::<StateInfo>() == 64);
const _: () = assert!(align_of::<StateInfo>() == 8);

// The stack stays L2-resident at 16 KiB.
const _: () = assert!(size_of::<StateInfo>() * (crate::MAX_PLY + 1) == 16_448);

pub(crate) struct Setup {
    pub mailbox: [Option<Piece>; 64],
    pub stm: Colour,
    pub rights: CastlingRights,
    pub ep: OptSquare,
    pub halfmove: u8,
    pub fullmove: u16,
    pub layout: CastlingLayout,
}

/// No `Clone`: the boxed state stack makes a copy quietly expensive.
pub struct Board {
    by_type: [Bitboard; 6],
    by_colour: [Bitboard; 2],
    mailbox: [Option<Piece>; 64],
    stm: Colour,
    /// At ply 0: made moves count from it, so unmaking one restores the number exactly even where
    /// the count has saturated.
    fullmove: u16,
    ply: u16,
    /// Fixed for the life of the position, so never in the undo record.
    layout: CastlingLayout,
    states: Box<[StateInfo; crate::MAX_PLY + 1]>,
    /// Separate from `states` because a game can outgrow `MAX_PLY`.
    history: Vec<u64>,
}

impl Board {
    // --- construction -----------------------------------------------------

    pub(crate) fn from_setup(setup: &Setup) -> Board {
        // Straight onto the heap, not a 16 KiB stack array moved there.
        let states: Box<[StateInfo; crate::MAX_PLY + 1]> =
            match alloc::vec![StateInfo::EMPTY; crate::MAX_PLY + 1]
                .into_boxed_slice()
                .try_into()
            {
                Ok(states) => states,
                Err(_) => unreachable!("the vector has exactly MAX_PLY + 1 entries"),
            };
        let mut board = Board {
            by_type: [Bitboard::EMPTY; 6],
            by_colour: [Bitboard::EMPTY; 2],
            mailbox: [None; 64],
            stm: setup.stm,
            fullmove: setup.fullmove,
            ply: 0,
            layout: setup.layout,
            states,
            history: Vec::new(),
        };
        for sq in Square::all() {
            if let Some(p) = setup.mailbox[sq.index()] {
                board.put_piece(p, sq);
            }
        }
        let castling = board.castling_key(setup.rights);
        let st = &mut board.states[0];
        st.rights = setup.rights;
        st.ep = setup.ep;
        st.halfmove = setup.halfmove;
        st.key ^= castling;
        if setup.stm as u8 == Colour::Black as u8 {
            st.key ^= zobrist::side();
        }
        if let Some(ep) = setup.ep.get() {
            board.states[0].key ^= board.ep_key(ep, setup.stm);
        }
        board.compute_check_info();
        board
    }

    // --- accessors --------------------------------------------------------

    #[inline]
    #[must_use]
    pub fn state(&self) -> &StateInfo {
        &self.states[self.ply as usize]
    }

    #[inline]
    fn state_mut(&mut self) -> &mut StateInfo {
        &mut self.states[self.ply as usize]
    }

    #[inline]
    #[must_use]
    pub fn key(&self) -> u64 {
        self.state().key
    }

    #[inline]
    #[must_use]
    pub fn pawn_key(&self) -> u64 {
        self.state().pawn_key
    }

    /// From scratch, for the fuzz test and `debug_assert`s.
    #[must_use]
    pub fn recompute_key(&self) -> u64 {
        let mut key = 0;
        for sq in Square::all() {
            if let Some(p) = self.mailbox[sq.index()] {
                key ^= zobrist::piece(p, sq);
            }
        }
        if self.stm as u8 == Colour::Black as u8 {
            key ^= zobrist::side();
        }
        key ^= self.castling_key(self.state().rights);
        if let Some(ep) = self.state().ep.get() {
            key ^= self.ep_key(ep, self.stm);
        }
        key
    }

    #[must_use]
    pub fn recompute_pawn_key(&self) -> u64 {
        let mut key = 0;
        for c in Colour::ALL {
            for sq in self.pieces(c, PieceType::Pawn) {
                key ^= zobrist::piece(Piece::new(c, PieceType::Pawn), sq);
            }
        }
        key
    }

    #[inline]
    #[must_use]
    pub fn side_to_move(&self) -> Colour {
        self.stm
    }

    #[inline]
    #[must_use]
    pub fn occupied(&self) -> Bitboard {
        self.by_colour[0] | self.by_colour[1]
    }

    #[inline]
    #[must_use]
    pub fn by_colour(&self, c: Colour) -> Bitboard {
        self.by_colour[c.index()]
    }

    #[inline]
    #[must_use]
    pub fn by_type(&self, pt: PieceType) -> Bitboard {
        self.by_type[pt.index()]
    }

    #[inline]
    #[must_use]
    pub fn pieces(&self, c: Colour, pt: PieceType) -> Bitboard {
        self.by_colour[c.index()] & self.by_type[pt.index()]
    }

    #[inline]
    #[must_use]
    pub fn piece_at(&self, sq: Square) -> Option<Piece> {
        self.mailbox[sq.index()]
    }

    /// # Panics
    ///
    /// If `c` has no king, which `from_fen` and legal play rule out.
    #[inline]
    #[must_use]
    pub fn king_square(&self, c: Colour) -> Square {
        self.pieces(c, PieceType::King)
            .lsb()
            .expect("a position always holds one king of each colour")
    }

    #[inline]
    #[must_use]
    pub fn checkers(&self) -> Bitboard {
        self.state().checkers
    }

    #[inline]
    #[must_use]
    pub fn in_check(&self) -> bool {
        self.state().checkers.any()
    }

    /// Never true in a position legal play reaches.
    #[must_use]
    pub fn opponent_in_check(&self) -> bool {
        let them = self.stm.flip();
        (self.attackers_to(self.king_square(them), self.occupied()) & self.by_colour(self.stm))
            .any()
    }

    #[inline]
    #[must_use]
    pub fn blockers(&self, c: Colour) -> Bitboard {
        self.state().blockers[c.index()]
    }

    #[inline]
    #[must_use]
    pub fn pinners(&self, c: Colour) -> Bitboard {
        self.state().pinners[c.index()]
    }

    #[inline]
    #[must_use]
    pub fn ep_square(&self) -> Option<Square> {
        self.state().ep.get()
    }

    #[inline]
    #[must_use]
    pub fn castling_rights(&self) -> CastlingRights {
        self.state().rights
    }

    #[inline]
    #[must_use]
    pub fn layout(&self) -> &CastlingLayout {
        &self.layout
    }

    #[inline]
    #[must_use]
    pub fn halfmove_clock(&self) -> u8 {
        self.state().halfmove
    }

    #[inline]
    #[must_use]
    pub fn fullmove_number(&self) -> u16 {
        let black_at_root = (self.stm as u8 == Colour::Black as u8) == self.ply.is_multiple_of(2);
        let black_moves = self.ply / 2 + u16::from(black_at_root && !self.ply.is_multiple_of(2));
        self.fullmove.saturating_add(black_moves)
    }

    #[inline]
    #[must_use]
    pub fn ply(&self) -> usize {
        self.ply as usize
    }

    /// Oldest first; empty after a FEN.
    #[inline]
    #[must_use]
    pub fn game_history(&self) -> &[u64] {
        &self.history
    }

    #[inline]
    #[must_use]
    pub fn plies_from_null(&self) -> usize {
        self.state().plies_from_null as usize
    }

    // --- attacks ----------------------------------------------------------

    // --- make / unmake ----------------------------------------------------

    // --- the mutation choke point -----------------------------------------
    // The only code that touches the piece sets, the mailbox and the running key.

    // --- derived state ----------------------------------------------------
}

/// Shredder FEN, the unambiguous spelling.
impl fmt::Debug for Board {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Board({})", self.to_fen(crate::fen::FenStyle::Shredder))
    }
}
