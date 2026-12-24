// SPDX-License-Identifier: GPL-3.0-or-later

//! Reads and writes FEN, the text form of a position. Castling rights can be read as `KQkq` or as
//! the rooks' files, but a board does not remember which it was given, so writing one takes a
//! [`FenStyle`].

use alloc::string::String;
use core::fmt::Write as _;

use crate::bitboard::Bitboard;
use crate::castling::{CastleSide, CastlingLayout, CastlingRights, ci};
use crate::position::{Board, Setup};
use crate::types::{Colour, File, OptSquare, Piece, PieceType, Rank, Square};

pub const START_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum FenError {
    /// Fewer than four fields or more than six.
    Fields,
    /// Not eight ranks of eight squares, or a pawn on the first or last rank.
    Placement,
    SideToMove,
    /// A character that names neither a side nor a file, or two different rooks named for one
    /// right.
    Castling,
    /// Neither `-` nor a square that an enemy pawn has just crossed with a double push. `make_move`
    /// takes that pawn off without checking that it is there, so any other square would corrupt the
    /// board.
    EnPassant,
    Counter,
    /// A side without exactly one king.
    Kings,
    /// More pawns and promoted pieces than a side's eight pawns can account for.
    Material,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FenStyle {
    /// `KQkq`, where each letter means the outermost rook on that side of the king. A castling rook
    /// that is not the outermost is written by its own file letter instead.
    XFen,
    /// Always the file letter of the rook that castles.
    Shredder,
}

impl Board {
    /// `core/tests/fen_rules.rs` lists every rule this applies, so a change to one must be made
    /// there too.
    ///
    /// # Errors
    ///
    /// The field that was refused.
    pub fn from_fen(fen: &str) -> Result<Board, FenError> {
        let fields: [&str; 6] = {
            let mut it = fen.split_whitespace();
            let mut out = ["", "", "", "", "0", "1"];
            let mut n = 0;
            for slot in &mut out {
                match it.next() {
                    Some(f) => {
                        *slot = f;
                        n += 1;
                    }
                    None => break,
                }
            }
            if n < 4 || it.next().is_some() {
                return Err(FenError::Fields);
            }
            out
        };

        let mailbox = parse_placement(fields[0])?;
        let stm = match fields[1] {
            "w" => Colour::White,
            "b" => Colour::Black,
            _ => return Err(FenError::SideToMove),
        };
        let mut kings = [None; 2];
        for c in Colour::ALL {
            let king = Piece::new(c, PieceType::King);
            let mut found = Square::all().filter(|sq| mailbox[sq.index()] == Some(king));
            match (found.next(), found.next()) {
                (Some(sq), None) => kings[c.index()] = Some(sq),
                _ => return Err(FenError::Kings),
            }
        }
        check_material(&mailbox)?;
        let (rights, layout) = parse_castling(fields[2], &mailbox, kings)?;
        let ep = match fields[3] {
            "-" => OptSquare::NONE,
            s => {
                let sq = Square::from_algebraic(s).ok_or(FenError::EnPassant)?;
                if sq.rank() != Rank::Six.relative(stm) {
                    return Err(FenError::EnPassant);
                }
                let (pushed, origin) = match stm {
                    Colour::White => (sq.index() - 8, sq.index() + 8),
                    Colour::Black => (sq.index() + 8, sq.index() - 8),
                };
                if mailbox[sq.index()].is_some()
                    || mailbox[origin].is_some()
                    || mailbox[pushed] != Some(Piece::new(stm.flip(), PieceType::Pawn))
                {
                    return Err(FenError::EnPassant);
                }
                OptSquare::some(sq)
            }
        };
        let halfmove = u8::try_from(counter(fields[4])?).unwrap_or(u8::MAX);
        let fullmove = u16::try_from(counter(fields[5])?).unwrap_or(u16::MAX);

        Ok(Board::from_setup(&Setup {
            mailbox,
            stm,
            rights,
            ep,
            halfmove,
            fullmove,
            layout,
        }))
    }

    /// The en passant square is written after every double push, even when no pawn can capture
    /// there, because the FEN standard says so.
    #[must_use]
    pub fn to_fen(&self, style: FenStyle) -> String {
        let mut out = String::with_capacity(90);
        for r in (0..8).rev() {
            let mut empty = 0;
            for f in 0..8 {
                let sq = Square::from_file_rank(File::new(f), Rank::new(r));
                match self.piece_at(sq) {
                    Some(p) => {
                        if empty > 0 {
                            let _ = write!(out, "{empty}");
                            empty = 0;
                        }
                        out.push(p.to_char());
                    }
                    None => empty += 1,
                }
            }
            if empty > 0 {
                let _ = write!(out, "{empty}");
            }
            if r > 0 {
                out.push('/');
            }
        }
        out.push(' ');
        out.push(match self.side_to_move() {
            Colour::White => 'w',
            Colour::Black => 'b',
        });
        out.push(' ');
        self.write_castling_field(&mut out, style);
        out.push(' ');
        match self.ep_square() {
            Some(sq) => {
                let _ = write!(out, "{sq}");
            }
            None => out.push('-'),
        }
        let _ = write!(out, " {} {}", self.halfmove_clock(), self.fullmove_number());
        out
    }

    fn write_castling_field(&self, out: &mut String, style: FenStyle) {
        let rights = self.castling_rights();
        if rights.is_empty() {
            out.push('-');
            return;
        }
        for c in Colour::ALL {
            for s in CastleSide::ALL {
                if !rights.has(c, s) {
                    continue;
                }
                let rf = self.layout().rook_from[ci(c, s)]
                    .get()
                    .expect("held right has a rook");
                let letter = match style {
                    FenStyle::Shredder => rf.file().to_char(),
                    FenStyle::XFen => {
                        if self.rook_outside(c, s, rf) {
                            rf.file().to_char()
                        } else {
                            match s {
                                CastleSide::King => 'k',
                                CastleSide::Queen => 'q',
                            }
                        }
                    }
                };
                out.push(match c {
                    Colour::White => letter.to_ascii_uppercase(),
                    Colour::Black => letter,
                });
            }
        }
    }

    /// Looks at the board and not at the layout, because any other rook, even a promoted one, may
    /// have moved to a square outside the one that castles.
    fn rook_outside(&self, c: Colour, s: CastleSide, rf: Square) -> bool {
        let rooks = self.pieces(c, PieceType::Rook) & Bitboard::rank(rf.rank());
        rooks.into_iter().any(|sq| match s {
            CastleSide::King => sq.file() > rf.file(),
            CastleSide::Queen => sq.file() < rf.file(),
        })
    }
}

/// Every piece that a side has beyond the starting set comes from a pawn that promoted, so those
/// pieces and the pawns it still has number at most eight.
fn check_material(mailbox: &[Option<Piece>; 64]) -> Result<(), FenError> {
    for c in Colour::ALL {
        let mut count = [0usize; 6];
        for p in mailbox.iter().flatten().filter(|p| p.colour() == c) {
            count[p.piece_type().index()] += 1;
        }
        let promoted: usize = [
            (PieceType::Queen, 1),
            (PieceType::Rook, 2),
            (PieceType::Bishop, 2),
            (PieceType::Knight, 2),
        ]
        .into_iter()
        .map(|(pt, start)| count[pt.index()].saturating_sub(start))
        .sum();
        if count[PieceType::Pawn.index()] + promoted > 8 {
            return Err(FenError::Material);
        }
    }
    Ok(())
}

/// A number too long for any integer reads as the largest one, which the caller then lowers to what
/// the board can hold.
fn counter(field: &str) -> Result<u64, FenError> {
    let digits = field.strip_prefix('+').unwrap_or(field);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(FenError::Counter);
    }
    Ok(digits.parse().unwrap_or(u64::MAX))
}

fn parse_placement(field: &str) -> Result<[Option<Piece>; 64], FenError> {
    let mut mailbox = [None; 64];
    let mut ranks = field.split('/');
    for r in (0..8u8).rev() {
        let rank = ranks.next().ok_or(FenError::Placement)?;
        let mut f = 0u8;
        for ch in rank.chars() {
            if let Some(d) = ch.to_digit(10) {
                if !(1..=8).contains(&d) {
                    return Err(FenError::Placement);
                }
                f = f.checked_add(d as u8).ok_or(FenError::Placement)?;
            } else {
                let p = Piece::from_char(ch).ok_or(FenError::Placement)?;
                if f >= 8 || (p.piece_type() == PieceType::Pawn && (r == 0 || r == 7)) {
                    return Err(FenError::Placement);
                }
                mailbox[Square::from_file_rank(File::new(f), Rank::new(r)).index()] = Some(p);
                f += 1;
            }
            if f > 8 {
                return Err(FenError::Placement);
            }
        }
        if f != 8 {
            return Err(FenError::Placement);
        }
    }
    if ranks.next().is_some() {
        return Err(FenError::Placement);
    }
    Ok(mailbox)
}

/// `K` and `Q` mean the outermost rook on that side of the king. A right whose king or rook is not
/// in place is dropped and not refused, because the field may be left over from earlier in the
/// game.
fn parse_castling(
    field: &str,
    mailbox: &[Option<Piece>; 64],
    kings: [Option<Square>; 2],
) -> Result<(CastlingRights, CastlingLayout), FenError> {
    let mut rights = CastlingRights::NONE;
    let mut rook_from = [OptSquare::NONE; 4];
    let mut king_from = [OptSquare::NONE; 2];
    if field == "-" {
        return Ok((rights, CastlingLayout::new(king_from, rook_from)));
    }
    for ch in field.chars() {
        let c = if ch.is_ascii_uppercase() {
            Colour::White
        } else if ch.is_ascii_lowercase() {
            Colour::Black
        } else {
            return Err(FenError::Castling);
        };
        let named = match ch.to_ascii_lowercase() {
            'k' | 'q' => None,
            other => Some(File::from_char(other).ok_or(FenError::Castling)?),
        };
        let back = Rank::One.relative(c);
        let ksq = kings[c.index()].ok_or(FenError::Castling)?;
        if ksq.rank() != back {
            continue;
        }
        let rook = Piece::new(c, PieceType::Rook);
        let rook_on =
            |file: File| mailbox[Square::from_file_rank(file, back).index()] == Some(rook);

        let found = match ch.to_ascii_lowercase() {
            'k' => File::ALL
                .iter()
                .rev()
                .copied()
                .find(|&f| f > ksq.file() && rook_on(f)),
            'q' => File::ALL
                .iter()
                .copied()
                .find(|&f| f < ksq.file() && rook_on(f)),
            _ => named.filter(|&f| f != ksq.file() && rook_on(f)),
        };
        let Some(file) = found else {
            continue;
        };
        let side = if file > ksq.file() {
            CastleSide::King
        } else {
            CastleSide::Queen
        };
        let rf = Square::from_file_rank(file, back);
        let i = ci(c, side);
        // One right may be named twice, as in `KH`, only if both letters mean the same rook.
        if let Some(prev) = rook_from[i].get()
            && prev != rf
        {
            return Err(FenError::Castling);
        }
        rook_from[i] = OptSquare::some(rf);
        king_from[c.index()] = OptSquare::some(ksq);
        rights = CastlingRights::from_bits(rights.bits() | CastlingRights::bit(c, side));
    }
    Ok((rights, CastlingLayout::new(king_from, rook_from)))
}
