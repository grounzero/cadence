// SPDX-License-Identifier: GPL-3.0-or-later

use alloc::string::String;
use core::fmt::{self, Write as _};
use core::mem::{align_of, size_of};

use crate::castling::CastleSide;
use crate::types::{File, PromoPiece, Square};

/// Bits 0 to 5 are the start square, 6 to 11 the target and 12 to 15 the kind of move. This order
/// lets one bit mask give the history tables' index, and another tell a capture or promotion from a
/// quiet move.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Move(u16);

/// Only for building a move. To learn what kind a `Move` is, test its bits with the methods below,
/// because nothing turns them back into a `MoveFlag`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum MoveFlag {
    Quiet = 0b0000,
    DoublePush = 0b0001,
    Castle = 0b0010,
    // 0b0011 reserved
    Capture = 0b0100,
    EnPassant = 0b0101,
    // 0b0110, 0b0111 reserved
    PromoN = 0b1000,
    PromoB = 0b1001,
    PromoR = 0b1010,
    PromoQ = 0b1011,
    PromoCapN = 0b1100,
    PromoCapB = 0b1101,
    PromoCapR = 0b1110,
    PromoCapQ = 0b1111,
}

const FROM_TO: u16 = 0x0FFF;
/// Every kind of move that captures has this bit, and no other kind does.
const CAPTURE_BIT: u16 = 0x4000;
/// Every kind of move that promotes has this bit, and no other kind does.
const PROMOTION_BIT: u16 = 0x8000;
const NOISY_MASK: u16 = CAPTURE_BIT | PROMOTION_BIT;

impl Move {
    /// No real move has these bits, which would mean a move from A1 to A1.
    pub const NULL: Move = Move(0);

    #[inline]
    const fn encode(from: Square, to: Square, flag: MoveFlag) -> Move {
        Move((from.index() as u16) | ((to.index() as u16) << 6) | ((flag as u16) << 12))
    }

    #[inline]
    const fn flag_bits(self) -> u16 {
        self.0 >> 12
    }

    #[must_use]
    pub const fn new_quiet(from: Square, to: Square) -> Move {
        Move::encode(from, to, MoveFlag::Quiet)
    }

    #[must_use]
    pub const fn new_double_push(from: Square, to: Square) -> Move {
        Move::encode(from, to, MoveFlag::DoublePush)
    }

    #[must_use]
    pub const fn new_capture(from: Square, to: Square) -> Move {
        Move::encode(from, to, MoveFlag::Capture)
    }

    /// `to` is the empty square where the capturing pawn lands, not the square of the pawn it
    /// takes.
    #[must_use]
    pub const fn new_en_passant(from: Square, to: Square) -> Move {
        Move::encode(from, to, MoveFlag::EnPassant)
    }

    /// Castling is written as the king taking its own rook, so `to` is the rook's square and not
    /// where the king lands.
    #[must_use]
    pub const fn new_castle(king_from: Square, rook_from: Square) -> Move {
        Move::encode(king_from, rook_from, MoveFlag::Castle)
    }

    #[must_use]
    pub const fn new_promotion(from: Square, to: Square, p: PromoPiece) -> Move {
        Move(Move::encode(from, to, MoveFlag::PromoN).0 | ((p as u16) << 12))
    }

    #[must_use]
    pub const fn new_promotion_capture(from: Square, to: Square, p: PromoPiece) -> Move {
        Move(Move::encode(from, to, MoveFlag::PromoCapN).0 | ((p as u16) << 12))
    }

    #[inline]
    #[must_use]
    pub const fn from_sq(self) -> Square {
        Square::new((self.0 & 63) as u8)
    }

    /// For castling this is the square of the king's own rook, not where the king lands.
    #[inline]
    #[must_use]
    pub const fn to_sq(self) -> Square {
        Square::new(((self.0 >> 6) & 63) as u8)
    }

    #[inline]
    #[must_use]
    pub const fn from_to(self) -> usize {
        (self.0 & FROM_TO) as usize
    }

    #[inline]
    #[must_use]
    pub const fn is_null(self) -> bool {
        self.0 == 0
    }

    /// False for castling, even though a rook stands on its `to` square.
    #[inline]
    #[must_use]
    pub const fn is_capture(self) -> bool {
        self.0 & CAPTURE_BIT != 0
    }

    #[inline]
    #[must_use]
    pub const fn is_promotion(self) -> bool {
        self.0 & PROMOTION_BIT != 0
    }

    #[inline]
    #[must_use]
    pub const fn is_noisy(self) -> bool {
        self.0 & NOISY_MASK != 0
    }

    #[inline]
    #[must_use]
    pub const fn is_castle(self) -> bool {
        self.flag_bits() == MoveFlag::Castle as u16
    }

    #[inline]
    #[must_use]
    pub const fn is_en_passant(self) -> bool {
        self.flag_bits() == MoveFlag::EnPassant as u16
    }

    #[inline]
    #[must_use]
    pub const fn is_double_push(self) -> bool {
        self.flag_bits() == MoveFlag::DoublePush as u16
    }

    #[inline]
    #[must_use]
    pub const fn promotion_piece(self) -> Option<PromoPiece> {
        if self.is_promotion() {
            Some(PromoPiece::ALL[(self.flag_bits() & 0b0011) as usize])
        } else {
            None
        }
    }

    /// Only meaningful for castling. A rook on a higher file than the king castles on the king
    /// side, and neither of them moves while the right lasts.
    #[inline]
    #[must_use]
    pub const fn castle_side(self) -> CastleSide {
        // Compared as numbers, because a `const fn` cannot call a derived comparison.
        if (self.to_sq().file() as u8) > (self.from_sq().file() as u8) {
            CastleSide::King
        } else {
            CastleSide::Queen
        }
    }

    #[inline]
    #[must_use]
    pub const fn to_bits(self) -> u16 {
        self.0
    }

    /// Takes any bits, even ones no real move has, so check a move read from outside before making
    /// it.
    #[inline]
    #[must_use]
    pub const fn from_bits(bits: u16) -> Move {
        Move(bits)
    }

    #[must_use]
    pub fn to_uci_chess960(self) -> String {
        if self.is_null() {
            return String::from("0000");
        }
        let mut out = String::with_capacity(5);
        let _ = write!(out, "{}{}", self.from_sq(), self.to_sq());
        if let Some(p) = self.promotion_piece() {
            out.push(p.to_char());
        }
        out
    }
}

/// Names the kind of move, so that a wrong kind cannot be mistaken for a wrong square.
impl fmt::Debug for Move {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_null() {
            return f.write_str("0000[Null]");
        }
        let name = match self.flag_bits() {
            0b0000 => "Quiet",
            0b0001 => "DoublePush",
            0b0010 => "Castle",
            0b0100 => "Capture",
            0b0101 => "EnPassant",
            0b1000 => "PromoN",
            0b1001 => "PromoB",
            0b1010 => "PromoR",
            0b1011 => "PromoQ",
            0b1100 => "PromoCapN",
            0b1101 => "PromoCapB",
            0b1110 => "PromoCapR",
            0b1111 => "PromoCapQ",
            reserved => return write!(f, "{}[Reserved(0b{reserved:04b})]", self.to_uci_chess960()),
        };
        write!(f, "{}[{name}]", self.to_uci_chess960())
    }
}

// There is no `Display`, because how to write a castling move depends on the board. There is no
// `Ord`, because sorting moves by their bits would mean nothing.

const _: () = assert!(size_of::<Move>() == 2);
const _: () = assert!(size_of::<Option<Move>>() == 4);
const _: () = assert!(FROM_TO == 0x0FFF && NOISY_MASK == 0xC000);

/// Castling is written as the king moving to where it lands. With `chess960` set, or where that
/// text would be wrong, it is written as the king taking its own rook.
#[must_use]
pub fn to_uci(m: Move, legal: &MoveList, chess960: bool) -> String {
    if !m.is_castle() || chess960 {
        return m.to_uci_chess960();
    }
    let kf = m.from_sq();
    let kd = castle_king_destination(m);
    if kd == kf || legal.contains(Move::new_quiet(kf, kd)) {
        // A king that lands where it stands would give `g1g1`, which is not a UCI move, and `f1g1`
        // would mean the quiet king move where that is legal.
        return m.to_uci_chess960();
    }
    let mut out = String::with_capacity(4);
    let _ = write!(out, "{kf}{kd}");
    out
}

fn castle_king_destination(m: Move) -> Square {
    let file = match m.castle_side() {
        CastleSide::King => File::G,
        CastleSide::Queen => File::C,
    };
    Square::from_file_rank(file, m.from_sq().rank())
}

/// Looks for the text among the legal moves, so promotion, en passant, castling and illegal moves
/// need no rules here. Text that is not ASCII must be refused first, because the slicing below
/// would panic inside a longer character.
#[must_use]
pub fn parse_uci(legal: &MoveList, s: &str) -> Option<Move> {
    if !s.is_ascii() || (s.len() != 4 && s.len() != 5) {
        return None;
    }
    // Must come before castling written as a king move: where `f1g1` could be both, it means the
    // quiet king move, as it does in `to_uci`.
    if let Some(m) = legal.iter().find(|m| m.to_uci_chess960() == s) {
        return Some(m);
    }
    if s.len() == 4 {
        let from = Square::from_algebraic(&s[..2])?;
        let to = Square::from_algebraic(&s[2..])?;
        return legal
            .iter()
            .find(|m| m.is_castle() && m.from_sq() == from && castle_king_destination(*m) == to);
    }
    None
}

/// Room to spare: the most moves a legal position is known to have is 218.
pub const MAX_MOVES: usize = 256;

#[derive(Clone)]
pub struct MoveList {
    moves: [Move; MAX_MOVES],
    len: u16,
}

impl MoveList {
    #[must_use]
    pub fn new() -> Self {
        MoveList {
            moves: [Move::NULL; MAX_MOVES],
            len: 0,
        }
    }

    /// A move that does not fit is dropped without a word, so `MAX_MOVES` has to be enough for
    /// every position.
    #[inline]
    pub fn push(&mut self, m: Move) {
        if let Some(slot) = self.moves.get_mut(self.len as usize) {
            *slot = m;
            self.len += 1;
        }
    }

    /// Puts `m` before all the others, which keep their order.
    pub fn push_front(&mut self, m: Move) {
        self.push(m);
        self.as_mut_slice().rotate_right(1);
    }

    /// Takes out `m` if it stands at or after `start`, and leaves the others in their order.
    pub fn remove_from(&mut self, start: usize, m: Move) {
        let moves = self.as_mut_slice();
        if let Some(at) = (start..moves.len()).find(|&at| moves[at] == m) {
            moves[at..].rotate_left(1);
            self.len -= 1;
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.len as usize
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[must_use]
    pub fn as_slice(&self) -> &[Move] {
        &self.moves[..self.len as usize]
    }

    #[must_use]
    pub fn as_mut_slice(&mut self) -> &mut [Move] {
        &mut self.moves[..self.len as usize]
    }

    pub fn iter(&self) -> impl Iterator<Item = Move> + '_ {
        self.as_slice().iter().copied()
    }

    #[must_use]
    pub fn contains(&self, m: Move) -> bool {
        self.as_slice().contains(&m)
    }
}

impl Default for MoveList {
    fn default() -> Self {
        Self::new()
    }
}

// `len` is a `u16`, because a `u8` would go back to 0 at 256 moves.
const _: () = assert!(size_of::<MoveList>() == 514);
const _: () = assert!(align_of::<MoveList>() == 2);

#[cfg(kani)]
mod proofs {
    use super::*;

    fn square() -> Square {
        let index: u8 = kani::any();
        kani::assume(index < 64);
        Square::new(index)
    }

    /// Kani tries every pair of squares, so `from` and `to` can be the same here, although no real
    /// move has that. A quiet move from A1 to A1 then has the bits of `Move::NULL`.
    #[kani::proof]
    #[kani::unwind(8)]
    fn a_move_decodes_to_what_built_it() {
        let (from, to) = (square(), square());
        let p = PromoPiece::ALL[usize::from(kani::any::<u8>() % 4)];
        let moves = [
            Move::new_quiet(from, to),
            Move::new_double_push(from, to),
            Move::new_capture(from, to),
            Move::new_en_passant(from, to),
            Move::new_castle(from, to),
            Move::new_promotion(from, to, p),
            Move::new_promotion_capture(from, to, p),
        ];
        for m in moves {
            assert!(m.from_sq() == from && m.to_sq() == to);
            assert!(Move::from_bits(m.to_bits()) == m);
            assert!(from == to || !m.is_null());
        }
        let [
            quiet,
            double,
            capture,
            en_passant,
            castle,
            promotion,
            promotion_capture,
        ] = moves;
        assert!(!quiet.is_noisy() && quiet.promotion_piece().is_none());
        assert!(double.is_double_push() && !double.is_noisy());
        assert!(capture.is_capture() && !capture.is_promotion() && !capture.is_en_passant());
        assert!(en_passant.is_en_passant() && en_passant.is_capture());
        assert!(castle.is_castle() && !castle.is_noisy());
        assert!(!promotion.is_capture() && promotion.promotion_piece() == Some(p));
        assert!(promotion_capture.is_capture() && promotion_capture.promotion_piece() == Some(p));
    }
}
