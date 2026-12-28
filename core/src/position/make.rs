// SPDX-License-Identifier: GPL-3.0-or-later

//! Making and unmaking moves. Once a board is set up, only `put_piece`, `remove_piece` and
//! `move_piece` may change its pieces, because they keep the piece sets, the mailbox and the keys
//! in step.

use super::{Board, StateInfo};
use crate::attacks;
use crate::bitboard::Bitboard;
use crate::castling::{CastlingRights, ci};
use crate::dirty::{DirtyPiece, DirtyPieces};
use crate::moves::Move;
use crate::types::{Colour, OptSquare, Piece, PieceType, Square};
use crate::zobrist;
use alloc::boxed::Box;

impl Board {
    /// `m` must be legal, as every move from `generate_legal` is, because nothing here checks it.
    ///
    /// # Panics
    ///
    /// If no piece stands on the start square, or if `MAX_PLY` moves are already made.
    pub fn make_move(&mut self, m: Move) -> DirtyPieces {
        let us = self.stm;
        let them = us.flip();
        let from = m.from_sq();
        let to = m.to_sq();
        let mover = self.mailbox[from.index()].expect("make_move: no piece on the from square");
        let old = *self.state();

        // Must come before any piece moves: `ep_key` looks at the pieces, and has to give the same
        // number as when it was put into the key.
        let mut key = old.key;
        if let Some(ep) = old.ep.get() {
            key ^= self.ep_key(ep, us);
        }

        // Must come before `put_piece` and the others are called, because they update the key of
        // whatever ply this names.
        self.ply += 1;
        *self.state_mut() = StateInfo {
            key,
            pawn_key: old.pawn_key,
            rights: old.rights,
            ep: OptSquare::NONE,
            halfmove: old.halfmove.saturating_add(1),
            captured: None,
            plies_from_null: old.plies_from_null.saturating_add(1),
            checkers: Bitboard::EMPTY,
            blockers: [Bitboard::EMPTY; 2],
            pinners: [Bitboard::EMPTY; 2],
        };

        let mut dirty = DirtyPieces::EMPTY;

        if m.is_castle() {
            let i = ci(us, m.castle_side());
            let king = Piece::new(us, PieceType::King);
            let rook = Piece::new(us, PieceType::Rook);
            let (kf, rf) = (from, to);
            let kt = self.layout.king_to[i].get().expect("castling: king_to");
            let rt = self.layout.rook_to[i].get().expect("castling: rook_to");
            // Both pieces must leave before either lands, because in Chess960 one can land on the
            // square the other started from.
            self.remove_piece(king, kf);
            self.remove_piece(rook, rf);
            self.put_piece(king, kt);
            self.put_piece(rook, rt);
            if kf != kt {
                dirty.push(DirtyPiece::moved(king, kf, kt));
            }
            if rf != rt {
                dirty.push(DirtyPiece::moved(rook, rf, rt));
            }
        } else {
            if m.is_capture() {
                let (victim, victim_sq) = if m.is_en_passant() {
                    (
                        Piece::new(them, PieceType::Pawn),
                        Square::new(to.index() as u8 ^ 8),
                    )
                } else {
                    (self.mailbox[to.index()].expect("capture: no victim"), to)
                };
                self.remove_piece(victim, victim_sq);
                self.state_mut().captured = Some(victim);
                dirty.push(DirtyPiece::removed(victim, victim_sq));
            }
            if let Some(promo) = m.promotion_piece() {
                let promoted = Piece::new(us, promo.piece_type());
                self.remove_piece(mover, from);
                self.put_piece(promoted, to);
                dirty.push(DirtyPiece::removed(mover, from));
                dirty.push(DirtyPiece::added(promoted, to));
            } else {
                self.move_piece(mover, from, to);
                dirty.push(DirtyPiece::moved(mover, from, to));
            }
            if m.is_double_push() {
                let ep = Square::new(usize::midpoint(from.index(), to.index()) as u8);
                self.state_mut().ep = OptSquare::some(ep);
                let ep_key = self.ep_key(ep, them);
                self.state_mut().key ^= ep_key;
            }
        }

        if mover.piece_type() as u8 == PieceType::Pawn as u8 || m.is_capture() {
            self.state_mut().halfmove = 0;
        }

        let rights = old
            .rights
            .masked(self.layout.update_mask[from.index()] & self.layout.update_mask[to.index()]);
        if rights != old.rights {
            let change = self.castling_key(old.rights) ^ self.castling_key(rights);
            let st = self.state_mut();
            st.key ^= change;
            st.rights = rights;
        }

        self.stm = them;
        self.state_mut().key ^= zobrist::side();

        self.compute_check_info();
        dirty
    }

    /// # Panics
    ///
    /// In debug builds, if nothing has been made.
    pub fn unmake_move(&mut self, m: Move) {
        debug_assert!(self.ply > 0, "unmake_move with nothing made");
        let them = self.stm;
        let us = them.flip();
        let from = m.from_sq();
        let to = m.to_sq();

        if m.is_castle() {
            let i = ci(us, m.castle_side());
            let king = Piece::new(us, PieceType::King);
            let rook = Piece::new(us, PieceType::Rook);
            let kt = self.layout.king_to[i].get().expect("castling: king_to");
            let rt = self.layout.rook_to[i].get().expect("castling: rook_to");
            // Both must leave before either goes back, for the same reason as in `make_move`.
            self.remove_piece(king, kt);
            self.remove_piece(rook, rt);
            self.put_piece(king, from);
            self.put_piece(rook, to);
        } else {
            if let Some(promo) = m.promotion_piece() {
                self.remove_piece(Piece::new(us, promo.piece_type()), to);
                self.put_piece(Piece::new(us, PieceType::Pawn), from);
            } else {
                let mover = self.mailbox[to.index()].expect("unmake: no piece on the to square");
                self.move_piece(mover, to, from);
            }
            if let Some(victim) = self.state().captured {
                let victim_sq = if m.is_en_passant() {
                    Square::new(to.index() as u8 ^ 8)
                } else {
                    to
                };
                self.put_piece(victim, victim_sq);
            }
        }

        self.stm = us;
        self.ply -= 1;
    }

    /// Makes a move of the game itself, which cannot be unmade. The key from before it joins the
    /// history, and the new position becomes ply 0.
    ///
    /// # Panics
    ///
    /// In debug builds, if a move made by a search has not been unmade.
    pub fn play(&mut self, m: Move) {
        debug_assert_eq!(self.ply, 0, "play with search moves on the stack");
        let key = self.key();
        self.make_move(m);
        // The new position's state, saved at ply 1, moves to ply 0. `fullmove_number` depends on
        // `ply`, so it must be called before that goes back to 0.
        self.states[0] = self.states[self.ply as usize];
        self.fullmove = self.fullmove_number();
        self.ply = 0;
        self.history.push(key);
    }

    /// Not `Clone`, so that nobody copies a board without noticing: it takes 16 KiB and the game's
    /// history.
    #[must_use]
    pub fn duplicate(&self) -> Board {
        Board {
            by_type: self.by_type,
            by_colour: self.by_colour,
            mailbox: self.mailbox,
            stm: self.stm,
            fullmove: self.fullmove,
            ply: self.ply,
            layout: self.layout,
            states: Box::new(*self.states),
            history: self.history.clone(),
        }
    }

    /// # Panics
    ///
    /// If `MAX_PLY` moves are already made.
    pub fn make_null_move(&mut self) {
        let us = self.stm;
        let old = *self.state();
        let mut key = old.key ^ zobrist::side();
        if let Some(ep) = old.ep.get() {
            key ^= self.ep_key(ep, us);
        }
        self.ply += 1;
        *self.state_mut() = StateInfo {
            key,
            pawn_key: old.pawn_key,
            rights: old.rights,
            ep: OptSquare::NONE,
            halfmove: old.halfmove.saturating_add(1),
            captured: None,
            plies_from_null: 0,
            checkers: Bitboard::EMPTY,
            blockers: [Bitboard::EMPTY; 2],
            pinners: [Bitboard::EMPTY; 2],
        };
        self.stm = us.flip();
        self.compute_check_info();
    }

    /// # Panics
    ///
    /// In debug builds, if nothing has been made.
    pub fn unmake_null_move(&mut self) {
        debug_assert!(self.ply > 0, "unmake_null_move with nothing made");
        self.stm = self.stm.flip();
        self.ply -= 1;
    }

    #[inline]
    pub(super) fn put_piece(&mut self, p: Piece, sq: Square) {
        debug_assert!(
            self.mailbox[sq.index()].is_none(),
            "put_piece onto an occupied square"
        );
        self.by_type[p.piece_type().index()].set(sq);
        self.by_colour[p.colour().index()].set(sq);
        self.mailbox[sq.index()] = Some(p);
        let k = zobrist::piece(p, sq);
        let st = self.state_mut();
        st.key ^= k;
        if p.piece_type() as u8 == PieceType::Pawn as u8 {
            st.pawn_key ^= k;
        }
    }

    #[inline]
    fn remove_piece(&mut self, p: Piece, sq: Square) {
        debug_assert!(
            self.mailbox[sq.index()] == Some(p),
            "remove_piece of the wrong piece"
        );
        self.by_type[p.piece_type().index()].clear(sq);
        self.by_colour[p.colour().index()].clear(sq);
        self.mailbox[sq.index()] = None;
        let k = zobrist::piece(p, sq);
        let st = self.state_mut();
        st.key ^= k;
        if p.piece_type() as u8 == PieceType::Pawn as u8 {
            st.pawn_key ^= k;
        }
    }

    #[inline]
    fn move_piece(&mut self, p: Piece, from: Square, to: Square) {
        debug_assert!(
            self.mailbox[from.index()] == Some(p),
            "move_piece of the wrong piece"
        );
        debug_assert!(
            self.mailbox[to.index()].is_none(),
            "move_piece onto an occupied square"
        );
        let both = from.bb() | to.bb();
        self.by_type[p.piece_type().index()] ^= both;
        self.by_colour[p.colour().index()] ^= both;
        self.mailbox[from.index()] = None;
        self.mailbox[to.index()] = Some(p);
        let k = zobrist::piece(p, from) ^ zobrist::piece(p, to);
        let st = self.state_mut();
        st.key ^= k;
        if p.piece_type() as u8 == PieceType::Pawn as u8 {
            st.pawn_key ^= k;
        }
    }

    /// 0 unless a pawn can legally capture there, so that positions the rules treat as the same
    /// have the same key. It looks only at where the pieces stand, so `make_move` and
    /// `recompute_key` always agree.
    #[inline]
    pub(super) fn ep_key(&self, ep: Square, capturer: Colour) -> u64 {
        // Pawns capture forward only, so this looks back from `ep` as a pawn of the other colour
        // would.
        let mut takers =
            attacks::pawn_attacks(capturer.flip(), ep) & self.pieces(capturer, PieceType::Pawn);
        let victim = Square::new(ep.index() as u8 ^ 8);
        let king = self.king_square(capturer);
        let enemies = self.by_colour(capturer.flip()).without(victim);
        while let Some(from) = takers.pop_lsb() {
            // Two pawns leave their squares at once, which can open a line to the king that no pin
            // shows.
            let occ = self.occupied().without(from).without(victim).with(ep);
            if (self.attackers_to(king, occ) & enemies).is_empty() {
                return zobrist::ep(ep.file());
            }
        }
        0
    }

    /// Each right's rook is part of the key, because two Chess960 positions can have the same
    /// pieces and the same rights but castle with different rooks.
    pub(super) fn castling_key(&self, rights: CastlingRights) -> u64 {
        let mut key = zobrist::castling(rights);
        for (i, rook) in self.layout.rook_from.iter().enumerate() {
            if let Some(rook) = rook.get()
                && rights.bits() & (1 << i) != 0
            {
                key ^= zobrist::castling_rook(i, rook.file());
            }
        }
        key
    }
}
