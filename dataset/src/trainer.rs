// SPDX-License-Identifier: GPL-3.0-or-later

//! The 32-byte form of a position that the trainer reads: the occupied squares, four bits for each
//! piece, the score, the result and both king squares. The layout is the trainer's own, and tests
//! in the `train` crate compare the two byte for byte.

use cadence_core::Colour;
use cadence_core::position::Board;
use cadence_core::types::Square;

pub const RECORD_LEN: usize = 32;

/// The result for the side to move.
pub const LOSS: u8 = 0;
pub const DRAW: u8 = 1;
pub const WIN: u8 = 2;

/// Everything is stored as the side to move sees it, except the opponent's king square, which is as
/// the opponent sees it. `score` and `result` must already be the side to move's.
///
/// # Panics
///
/// If an occupied square holds no piece, which a board never allows.
#[must_use]
pub fn encode(board: &Board, score: i16, result: u8) -> [u8; RECORD_LEN] {
    let mover = board.side_to_move();
    let seen = |sq: Square| -> usize {
        if mover == Colour::White {
            sq.index()
        } else {
            sq.flip_vertical().index()
        }
    };
    let mut occupancy = 0_u64;
    let mut pieces = [0_u8; 64];
    for sq in board.occupied() {
        let piece = board
            .piece_at(sq)
            .expect("an occupied square holds a piece");
        let theirs = u8::from(piece.colour() != mover);
        let at = seen(sq);
        occupancy |= 1 << at;
        pieces[at] = piece.piece_type() as u8 | theirs << 3;
    }
    let mut out = [0_u8; RECORD_LEN];
    out[..8].copy_from_slice(&occupancy.to_le_bytes());
    let mut n = 0;
    for (at, &piece) in pieces.iter().enumerate() {
        if occupancy >> at & 1 == 1 {
            out[8 + n / 2] |= piece << (4 * (n % 2));
            n += 1;
        }
    }
    out[24..26].copy_from_slice(&score.to_le_bytes());
    out[26] = result;
    out[27] = seen(board.king_square(mover)) as u8;
    out[28] = (seen(board.king_square(mover.flip())) ^ 0b11_1000) as u8;
    out
}

#[cfg(test)]
mod tests {
    use cadence_core::Colour;
    use cadence_core::position::Board;

    use super::{LOSS, RECORD_LEN, WIN, encode};

    /// Written from the layout alone and not from `encode`, so that the two check each other. It
    /// leaves out the king squares, which the `train` crate's tests compare with the trainer's own.
    fn decode(r: &[u8; RECORD_LEN]) -> (Vec<(usize, u8)>, i16, u8) {
        let mut occupancy = [0; 8];
        occupancy.copy_from_slice(&r[..8]);
        let occupancy = u64::from_le_bytes(occupancy);
        let mut pieces = Vec::new();
        for sq in 0..64 {
            if occupancy >> sq & 1 == 1 {
                let n = pieces.len();
                pieces.push((sq, (r[8 + n / 2] >> (4 * (n % 2))) & 0xf));
            }
        }
        let score = i16::from_le_bytes([r[24], r[25]]);
        (pieces, score, r[26])
    }

    fn pieces_of(board: &Board) -> Vec<(usize, bool, u8)> {
        let mut want: Vec<(usize, bool, u8)> = board
            .occupied()
            .into_iter()
            .map(|sq| {
                let p = board.piece_at(sq).expect("a piece");
                (
                    sq.index(),
                    p.colour() == Colour::White,
                    p.piece_type() as u8,
                )
            })
            .collect();
        want.sort_unstable();
        want
    }

    #[test]
    fn a_black_to_move_record_reads_back_as_the_board() {
        let board = Board::from_fen("r3k2r/ppp2ppp/2n5/3qp3/3P4/2N2N2/PPP2PPP/R2QK2R b KQkq - 0 9")
            .expect("a position");
        let (pieces, score, result) = decode(&encode(&board, -37, WIN));
        let mut seen: Vec<(usize, bool, u8)> = pieces
            .iter()
            .map(|&(sq, nibble)| (sq ^ 0b11_1000, nibble >> 3 == 1, nibble & 7))
            .collect();
        seen.sort_unstable();
        assert_eq!(seen, pieces_of(&board));
        assert_eq!(-score, 37, "the score White-relative");
        assert_eq!(result, WIN, "Black to move and winning");
    }

    #[test]
    fn a_white_to_move_record_is_not_flipped() {
        let board = Board::from_fen(cadence_core::START_FEN).expect("the start");
        let (pieces, score, result) = decode(&encode(&board, 12, LOSS));
        let mut seen: Vec<(usize, bool, u8)> = pieces
            .iter()
            .map(|&(sq, nibble)| (sq, nibble >> 3 == 0, nibble & 7))
            .collect();
        seen.sort_unstable();
        assert_eq!(seen, pieces_of(&board));
        assert_eq!((score, result), (12, LOSS));
    }
}
