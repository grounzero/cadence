// SPDX-License-Identifier: GPL-3.0-or-later

//! The rules of chess, and the one definition of which neural network input a piece on a square is.
//! `alloc` is needed because the board keeps its states and the game's history on the heap.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

/// The deepest ply a search can reach, which sizes everything kept for each ply. A game can be
/// longer than this, so the board keeps the game's keys separately.
pub const MAX_PLY: usize = 256;

pub mod attacks;
pub mod bitboard;
pub mod castling;
pub mod chess960;
pub mod cycles;
pub mod dirty;
pub mod features;
pub mod fen;
mod magic;
pub mod movegen;
pub mod moves;
pub mod perft;
pub mod position;
pub mod random;
pub mod types;
pub mod zobrist;

pub use bitboard::Bitboard;
pub use castling::{CastleSide, CastlingRights};
pub use dirty::{DirtyPiece, DirtyPieces, MAX_DIRTY, MAX_DIRTY_REACHABLE};
pub use features::{
    KING_BUCKET, KING_BUCKETS, NUM_INPUTS, bucketed_feature_index, feature_index, king_bucket,
    mirrored_feature_index, mirrors,
};
pub use fen::{FenError, FenStyle, START_FEN};
pub use movegen::{append_quiet, generate_legal, generate_noisy, has_legal_move, is_legal};
pub use moves::{MAX_MOVES, Move, MoveList, parse_uci, to_uci};
pub use perft::{perft, perft_divide};
pub use position::{Board, StateInfo};
pub use types::{Colour, OptSquare, Piece, PieceType, Square};
