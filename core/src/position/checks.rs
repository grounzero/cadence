// SPDX-License-Identifier: GPL-3.0-or-later

//! What attacks a square, and what follows from that: castling, checks and pins.

use super::Board;
use crate::attacks;
use crate::bitboard::Bitboard;
use crate::castling::{CastleSide, ci};
use crate::moves::Move;
use crate::types::{Colour, PieceType, PromoPiece, Square};

impl Board {
    /// Gives the attackers of both colours. The caller passes the occupied squares, because
    /// castling, king moves and exchanges each have to ask with some pieces lifted off the board.
    #[must_use]
    pub fn attackers_to(&self, sq: Square, occ: Bitboard) -> Bitboard {
        // Pawns capture forward only, so this looks back from `sq` as a pawn of the other colour
        // would.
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

    /// The king and the rook are both lifted off before looking for attacks. In
    /// `4k3/8/8/8/8/8/8/rRK5 w B` only the castling rook shields the king from the rook on a1, and
    /// castling would move it away.
    #[must_use]
    pub fn can_castle(&self, c: Colour, s: CastleSide) -> bool {
        let i = ci(c, s);
        if !self.state().rights.has(c, s) {
            return false;
        }
        // Never fails for a right that is held, because the FEN parser sets the right and its
        // squares together.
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
            // Such a move gives check by landing where its piece attacks the king, or by leaving a
            // line that it alone was blocking. The occupied squares from before the move will do:
            // if the piece stood between its target and the king, it would be attacking the king
            // already.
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
        // The enemy king counts as a checking piece when the kings touch, which only a FEN can set
        // up. The move generator that the tests compare with counts it too, so leaving it out here
        // would make the two disagree.
        let checkers = self.attackers_to(ksq, occ) & self.by_colour(us.flip());
        let white = self.slider_blockers(Colour::White);
        let black = self.slider_blockers(Colour::Black);
        let st = self.state_mut();
        st.checkers = checkers;
        st.blockers = [white.0, black.0];
        st.pinners = [white.1, black.1];
    }

    /// Counts what stands between with every piece on the board, so a piece that gives check is
    /// itself the blocker of another one behind it on the same line.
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
