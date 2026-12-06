// SPDX-License-Identifier: GPL-3.0-or-later

//! What attacks a square, whether a castle is legal, whether a move gives check, and the check and pin sets.

use super::Board;
use crate::attacks;
use crate::bitboard::Bitboard;
use crate::castling::{CastleSide, ci};
use crate::mv::Move;
use crate::types::{Colour, PieceType, PromoPiece, Square};

/// Where each kind of piece checks the other side's king from, read once for a node's moves.
#[derive(Clone, Copy, Debug)]
pub struct CheckSquares {
    from: [Bitboard; 6],
    king: Square,
    blockers: Bitboard,
}

impl Board {
    #[must_use]
    pub fn check_squares(&self) -> CheckSquares {
        let them = self.stm.flip();
        let king = self.king_square(them);
        let occ = self.occupied();
        let rook = attacks::rook_attacks(king, occ);
        let bishop = attacks::bishop_attacks(king, occ);
        CheckSquares {
            from: [
                attacks::pawn_attacks(them, king),
                attacks::knight_attacks(king),
                bishop,
                rook,
                rook | bishop,
                Bitboard::EMPTY,
            ],
            king,
            blockers: self.blockers(them),
        }
    }

    /// [`Board::gives_check`] from squares read earlier at the same position.
    ///
    /// # Panics
    ///
    /// If `m.from_sq()` is empty.
    #[must_use]
    pub fn gives_check_from(&self, squares: &CheckSquares, m: Move) -> bool {
        if m.is_castle() || m.is_en_passant() || m.is_promotion() {
            return self.gives_check(m);
        }
        let (from, to) = (m.from_sq(), m.to_sq());
        let mover = self.mailbox[from.index()].expect("a piece moves");
        squares.from[mover.piece_type().index()].contains(to)
            || (squares.blockers.contains(from) && !attacks::aligned(from, squares.king, to))
    }

    /// Both colours, under the caller's occupancy, which castling, evasion and SEE each lift pieces
    /// from.
    #[must_use]
    pub fn attackers_to(&self, sq: Square, occ: Bitboard) -> Bitboard {
        // A White pawn attacks `sq` from the squares a Black pawn on `sq` would attack, and
        // vice versa.
        let pawns = (attacks::pawn_attacks(Colour::Black, sq)
            & self.pieces(Colour::White, PieceType::Pawn))
            | (attacks::pawn_attacks(Colour::White, sq)
                & self.pieces(Colour::Black, PieceType::Pawn));
        let queens = self.by_type(PieceType::Queen);
        pawns
            | (attacks::knight_attacks(sq) & self.by_type(PieceType::Knight))
            | (attacks::king_attacks(sq) & self.by_type(PieceType::King))
            | (attacks::rook_attacks(sq, occ) & (self.by_type(PieceType::Rook) | queens))
            | (attacks::bishop_attacks(sq, occ) & (self.by_type(PieceType::Bishop) | queens))
    }

    /// With king and rook both lifted: in `4k3/8/8/8/8/8/8/rRK5 w B` the castling rook is what
    /// shields the king from a1.
    #[must_use]
    pub fn can_castle(&self, c: Colour, s: CastleSide) -> bool {
        let i = ci(c, s);
        if !self.state().rights.has(c, s) {
            return false;
        }
        // Held rights always have their squares: the parser guarantees it.
        let (Some(kf), Some(rf)) = (
            self.layout.king_from[c.index()].get(),
            self.layout.rook_from[i].get(),
        ) else {
            return false;
        };
        if (self.occupied() & self.layout.must_be_empty[i]).any() {
            return false;
        }
        let occ = self.occupied().without(kf).without(rf);
        let them = self.by_colour(c.flip());
        for sq in self.layout.king_path[i] {
            if (self.attackers_to(sq, occ) & them).any() {
                return false;
            }
        }
        true
    }

    /// Without making the move.
    ///
    /// # Panics
    ///
    /// If `m.from_sq()` is empty.
    #[must_use]
    pub fn gives_check(&self, m: Move) -> bool {
        let us = self.stm;
        let them = us.flip();
        let ksq = self.king_square(them);
        let from = m.from_sq();
        let to = m.to_sq();
        let mut occ = self.occupied();
        if !(m.is_castle() || m.is_en_passant() || m.is_promotion()) {
            // The squares the mover's kind attacks the king from, and a blocker of our own slider
            // leaving its line.
            let mover = self.mailbox[from.index()].expect("a piece moves");
            let direct = match mover.piece_type() {
                PieceType::Pawn => attacks::pawn_attacks(them, ksq),
                PieceType::Knight => attacks::knight_attacks(ksq),
                PieceType::Bishop => attacks::bishop_attacks(ksq, occ),
                PieceType::Rook => attacks::rook_attacks(ksq, occ),
                PieceType::Queen => attacks::queen_attacks(ksq, occ),
                PieceType::King => Bitboard::EMPTY,
            };
            return direct.contains(to)
                || (self.blockers(them).contains(from) && !attacks::aligned(from, ksq, to));
        }
        let mut rq = self.pieces(us, PieceType::Rook) | self.pieces(us, PieceType::Queen);
        let mut bq = self.pieces(us, PieceType::Bishop) | self.pieces(us, PieceType::Queen);
        let mut knights = self.pieces(us, PieceType::Knight);
        let mut pawns = self.pieces(us, PieceType::Pawn);

        if m.is_castle() {
            let i = ci(us, m.castle_side());
            let (Some(kt), Some(rt)) = (self.layout.king_to[i].get(), self.layout.rook_to[i].get())
            else {
                return false;
            };
            occ = occ.without(from).without(to).with(kt).with(rt);
            rq = rq.without(to).with(rt);
        } else {
            occ = occ.without(from).with(to);
            if m.is_en_passant() {
                occ = occ.without(Square::new(to.index() as u8 ^ 8));
            }
            let mover = self.mailbox[from.index()].expect("a piece moves");
            match mover.piece_type() {
                PieceType::Pawn => {
                    pawns = pawns.without(from);
                    match m.promotion_piece().map(PromoPiece::piece_type) {
                        None => pawns = pawns.with(to),
                        Some(PieceType::Knight) => knights = knights.with(to),
                        Some(PieceType::Bishop) => bq = bq.with(to),
                        Some(PieceType::Rook) => rq = rq.with(to),
                        Some(_) => {
                            rq = rq.with(to);
                            bq = bq.with(to);
                        }
                    }
                }
                PieceType::Knight => knights = knights.without(from).with(to),
                PieceType::Bishop => bq = bq.without(from).with(to),
                PieceType::Rook => rq = rq.without(from).with(to),
                PieceType::Queen => {
                    rq = rq.without(from).with(to);
                    bq = bq.without(from).with(to);
                }
                PieceType::King => {}
            }
        }
        ((attacks::rook_attacks(ksq, occ) & rq)
            | (attacks::bishop_attacks(ksq, occ) & bq)
            | (attacks::knight_attacks(ksq) & knights)
            | (attacks::pawn_attacks(them, ksq) & pawns))
            .any()
    }

    pub(super) fn compute_check_info(&mut self) {
        let us = self.stm;
        let occ = self.occupied();
        let ksq = self.king_square(us);
        // The enemy king is not excluded: adjacent kings are unreachable, and the cross-check generator
        // decides legality the same way.
        let checkers = self.attackers_to(ksq, occ) & self.by_colour(us.flip());
        let white = self.slider_blockers(Colour::White);
        let black = self.slider_blockers(Colour::Black);
        let st = self.state_mut();
        st.checkers = checkers;
        st.blockers = [white.0, black.0];
        st.pinners = [white.1, black.1];
    }

    /// Full occupancy, so a slider behind a checking slider counts the checker as its blocker.
    fn slider_blockers(&self, c: Colour) -> (Bitboard, Bitboard) {
        let ksq = self.king_square(c);
        let them = c.flip();
        let occ = self.occupied();
        let queens = self.pieces(them, PieceType::Queen);
        let snipers = (attacks::rook_attacks(ksq, Bitboard::EMPTY)
            & (self.pieces(them, PieceType::Rook) | queens))
            | (attacks::bishop_attacks(ksq, Bitboard::EMPTY)
                & (self.pieces(them, PieceType::Bishop) | queens));
        let mut blockers = Bitboard::EMPTY;
        let mut pinners = Bitboard::EMPTY;
        for sniper in snipers {
            let between = attacks::between(ksq, sniper) & occ;
            if between.any() && !between.more_than_one() {
                blockers |= between;
                pinners.set(sniper);
            }
        }
        (blockers, pinners)
    }
}
