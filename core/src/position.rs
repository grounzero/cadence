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

/// What a move changes besides the pieces and the side to move, saved once for each ply.
/// `unmake_move` gets it back by returning to the entry before, so it works nothing out again.
#[derive(Clone, Copy)]
#[repr(align(64))]
pub struct StateInfo {
    pub key: u64,
    pub pawn_key: u64,
    pub rights: CastlingRights,
    /// Set after every double push, but part of the key only when a pawn can legally capture there.
    pub ep: OptSquare,
    pub halfmove: u8,
    /// The piece the last move took, by en passant or otherwise, for `unmake_move` to put back.
    pub captured: Option<Piece>,
    /// The search for a repetition stops at a null move, because a position from before one does
    /// not count as repeated even if the keys agree.
    pub plies_from_null: u16,
    pub checkers: Bitboard,
    /// For each side's king, the pieces of either colour that alone shield it from an enemy rook,
    /// bishop or queen. Its own are pinned, and the enemy's can give check by moving away.
    pub blockers: [Bitboard; 2],
    pub pinners: [Bitboard; 2],
}

impl StateInfo {
    /// Used in place of `Default`, which `OptSquare` leaves out on purpose.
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

// Exactly one 64-byte cache line, because `state()` is read more often than almost anything else
// and an entry lying across two lines would take two fetches.
const _: () = assert!(size_of::<StateInfo>() == 64);
const _: () = assert!(align_of::<StateInfo>() == 64);

// 16 KiB, so that the whole stack fits in the processor's second-level cache.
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

/// There is no `Clone`, because it would hide how much a copy costs: use [`Board::duplicate`].
pub struct Board {
    by_type: [Bitboard; 6],
    by_colour: [Bitboard; 2],
    mailbox: [Option<Piece>; 64],
    stm: Colour,
    /// The number at ply 0, to which `fullmove_number` adds the moves made since. Counting it up
    /// and down instead would lose the true number once it reached the largest a `u16` holds.
    fullmove: u16,
    ply: u16,
    layout: CastlingLayout,
    states: Box<[StateInfo; crate::MAX_PLY + 1]>,
    /// Separate from `states`, because a game can be longer than `MAX_PLY`.
    history: Vec<u64>,
}

impl Board {
    pub(crate) fn from_setup(setup: &Setup) -> Board {
        // Built on the heap from the start, because an array would first take 16 KiB of stack.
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

    /// Works the key out from the whole board, for tests to compare with the one `make_move` keeps
    /// up to date.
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
    /// If `c` has no king, which neither `from_fen` nor a legal move can bring about.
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

    /// Whether the side to move could take the king. No game reaches such a position, but a FEN can
    /// set one up.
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

    /// The keys of the positions before ply 0, oldest first. Empty for a board just read from a
    /// FEN.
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
}

/// Written as Shredder-FEN, which always names the rooks that can castle by their files.
impl fmt::Debug for Board {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Board({})", self.to_fen(crate::fen::FenStyle::Shredder))
    }
}
