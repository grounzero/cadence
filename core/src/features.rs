// SPDX-License-Identifier: GPL-3.0-or-later

//! Which input of the neural network a piece on a square is. Training and play must agree on it, so
//! this depends on `types` alone, where no change to the board can alter it.

use crate::types::{Colour, Piece, Square};

/// Two colours, six types of piece and 64 squares.
pub const NUM_INPUTS: usize = 768;

/// Every trained net depends on this order. A net read in a different one still runs without an
/// error, and the only sign is that it trained well and plays badly.
#[inline]
#[must_use]
pub const fn feature_index(persp: Colour, piece: Piece, sq: Square) -> usize {
    let rel_colour = piece.colour().index() ^ persp.index();
    let flip = if (persp as u8) == 0 { 0 } else { 56 };
    let rel_sq = sq.index() ^ flip;
    rel_colour * 384 + piece.piece_type().index() * 64 + rel_sq
}

/// The board is flipped left to right while this side's own king is on files e to h, so that one
/// set of weights serves both halves. Only a net trained with mirrored inputs can be read with
/// this.
#[inline]
#[must_use]
pub const fn mirrored_feature_index(
    persp: Colour,
    king: Square,
    piece: Piece,
    sq: Square,
) -> usize {
    let mirror = if mirrors(king) { 7 } else { 0 };
    feature_index(persp, piece, sq) ^ mirror
}

#[inline]
#[must_use]
pub const fn mirrors(king: Square) -> bool {
    king.file().index() > 3
}

/// A net can hold several full sets of `NUM_INPUTS` rows, called buckets, and choose one by where
/// the side's own king stands.
pub const KING_BUCKETS: usize = 4;

/// The bucket for a king on files a to d, one row for each rank counted from its own back rank. The
/// trainer is given this same table, so that training and play cannot use different ones.
#[rustfmt::skip]
pub const KING_BUCKET: [usize; 32] = [
    0, 0, 1, 1,
    2, 2, 2, 2,
    3, 3, 3, 3,
    3, 3, 3, 3,
    3, 3, 3, 3,
    3, 3, 3, 3,
    3, 3, 3, 3,
    3, 3, 3, 3,
];

/// Files e to h fold onto d to a, to match the flip in [`mirrored_feature_index`]. A king that
/// changes bucket, or crosses between the d and e files, changes every input its side reads.
#[inline]
#[must_use]
pub const fn king_bucket(persp: Colour, king: Square) -> usize {
    let file = king.file().index();
    let folded = if file > 3 { 7 - file } else { file };
    KING_BUCKET[king.rank().relative(persp).index() * 4 + folded]
}

/// Only a net trained with these king buckets over mirrored inputs can be read with this.
#[inline]
#[must_use]
pub const fn bucketed_feature_index(
    persp: Colour,
    king: Square,
    piece: Piece,
    sq: Square,
) -> usize {
    king_bucket(persp, king) * NUM_INPUTS + mirrored_feature_index(persp, king, piece, sq)
}

// These hold the order that every trained net was trained with. If one fails, correct the code and
// not the assertion.
const _: () = assert!(feature_index(Colour::White, Piece::WPawn, Square::A1) == 0);
const _: () = assert!(feature_index(Colour::White, Piece::WPawn, Square::H8) == 63);
const _: () = assert!(feature_index(Colour::White, Piece::WKnight, Square::A1) == 64);
const _: () = assert!(feature_index(Colour::White, Piece::WBishop, Square::A1) == 128);
const _: () = assert!(feature_index(Colour::White, Piece::WRook, Square::A1) == 192);
const _: () = assert!(feature_index(Colour::White, Piece::WQueen, Square::A1) == 256);
const _: () = assert!(feature_index(Colour::White, Piece::WKing, Square::A1) == 320);
const _: () = assert!(feature_index(Colour::White, Piece::WKing, Square::H8) == 383);
const _: () = assert!(feature_index(Colour::White, Piece::BPawn, Square::A1) == 384);
const _: () = assert!(feature_index(Colour::White, Piece::BKing, Square::H8) == 767);
// For Black, its own pieces come first and the ranks are turned round.
const _: () = assert!(feature_index(Colour::Black, Piece::BPawn, Square::A8) == 0);
const _: () = assert!(feature_index(Colour::Black, Piece::BPawn, Square::H1) == 63);
const _: () = assert!(feature_index(Colour::Black, Piece::BKing, Square::H1) == 383);
const _: () = assert!(feature_index(Colour::Black, Piece::WPawn, Square::A8) == 384);
const _: () = assert!(feature_index(Colour::Black, Piece::WKing, Square::E1) == 384 + 320 + 60);
const _: () = assert!(feature_index(Colour::Black, Piece::WKing, Square::H1) == 767);
// The flip starts between the d and e files, so a king is placed on each side of that line.
const _: () =
    assert!(mirrored_feature_index(Colour::White, Square::D1, Piece::WPawn, Square::A1) == 0);
const _: () =
    assert!(mirrored_feature_index(Colour::White, Square::E1, Piece::WPawn, Square::A1) == 7);
const _: () =
    assert!(mirrored_feature_index(Colour::White, Square::E1, Piece::WKing, Square::E1) == 323);
const _: () =
    assert!(mirrored_feature_index(Colour::Black, Square::H8, Piece::BKing, Square::H8) == 320);
const _: () =
    assert!(mirrored_feature_index(Colour::Black, Square::A8, Piece::WPawn, Square::A8) == 384);
// On the back rank the bucket changes between the b and c files, and so between f and g on the
// flipped half. Each side counts ranks from its own back rank.
const _: () = assert!(king_bucket(Colour::White, Square::B1) == 0);
const _: () = assert!(king_bucket(Colour::White, Square::C1) == 1);
const _: () = assert!(king_bucket(Colour::White, Square::E1) == 1);
const _: () = assert!(king_bucket(Colour::White, Square::G1) == 0);
const _: () = assert!(king_bucket(Colour::White, Square::H2) == 2);
const _: () = assert!(king_bucket(Colour::White, Square::E8) == 3);
const _: () = assert!(king_bucket(Colour::Black, Square::E8) == 1);
const _: () = assert!(king_bucket(Colour::Black, Square::G8) == 0);
const _: () = assert!(king_bucket(Colour::Black, Square::A7) == 2);
const _: () = assert!(king_bucket(Colour::Black, Square::E1) == 3);
const _: () =
    assert!(bucketed_feature_index(Colour::White, Square::G1, Piece::WPawn, Square::A1) == 7);
const _: () =
    assert!(bucketed_feature_index(Colour::White, Square::E1, Piece::WPawn, Square::A1) == 775);
const _: () =
    assert!(bucketed_feature_index(Colour::White, Square::A3, Piece::WPawn, Square::A1) == 2304);
const _: () =
    assert!(bucketed_feature_index(Colour::Black, Square::G8, Piece::BKing, Square::G8) == 321);
const _: () =
    assert!(bucketed_feature_index(Colour::Black, Square::E7, Piece::WPawn, Square::A8) == 1927);
