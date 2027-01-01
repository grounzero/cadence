// SPDX-License-Identifier: GPL-3.0-or-later

//! Compares the engine's feature index with the trainer's for every perspective, colour, piece and
//! square. If the two disagreed, a trained net would still load, but it would play badly.

use bullet_lib::game::inputs::{Chess768, ChessBucketsMirrored, SparseInputType};
use bulletformat::ChessBoard;
use cadence_core::features::{
    KING_BUCKET, KING_BUCKETS, NUM_INPUTS, bucketed_feature_index, feature_index,
    mirrored_feature_index,
};
use cadence_core::{Colour, Piece, PieceType, Square};

/// Stored as the trainer stores a position, from the side to move's view.
fn record(piece: Piece, sq: Square, mover: Colour) -> ChessBoard {
    let mut bitboards = [0_u64; 8];
    let bit = 1_u64 << sq.index();
    bitboards[piece.colour().index()] |= bit;
    bitboards[2 + piece.piece_type().index()] |= bit;
    ChessBoard::from_raw(bitboards, mover.index(), 0, 0.5).expect("a one-piece record")
}

/// The trainer gives one index from the mover's view and one from the other side's, which are the
/// engine's two perspectives.
#[test]
fn every_feature_index_is_the_trainers() {
    assert_eq!(Chess768.num_inputs(), NUM_INPUTS);
    let mut compared = 0;
    for mover in [Colour::White, Colour::Black] {
        for colour in [Colour::White, Colour::Black] {
            for kind in PieceType::ALL {
                for index in 0..64 {
                    let (piece, sq) = (Piece::new(colour, kind), Square::new(index));
                    let mut trainer = Vec::new();
                    Chess768.map_features(&record(piece, sq, mover), |stm, ntm| {
                        trainer.push((stm, ntm));
                    });
                    let engine = (
                        feature_index(mover, piece, sq),
                        feature_index(mover.flip(), piece, sq),
                    );
                    assert_eq!(trainer, [engine], "{piece:?} on {sq:?}, {mover:?} to move");
                    compared += 2;
                }
            }
        }
    }
    assert_eq!(compared, 2 * 2 * 6 * 2 * 64);
}

fn with_kings(pieces: [(Piece, Square); 3], mover: Colour) -> ChessBoard {
    let mut bitboards = [0_u64; 8];
    for (piece, sq) in pieces {
        let bit = 1_u64 << sq.index();
        bitboards[piece.colour().index()] |= bit;
        bitboards[2 + piece.piece_type().index()] |= bit;
    }
    ChessBoard::from_raw(bitboards, mover.index(), 0, 0.5).expect("a three-piece record")
}

/// Every pair of king squares is tried, because the index depends on where a perspective's own king
/// stands. The trainer lists a position's features in its own order, so both lists are sorted
/// before they are compared. No other test reads the trainer's mirrored inputs without buckets.
#[test]
fn every_mirrored_feature_index_is_the_trainers() {
    let inputs = ChessBucketsMirrored::default();
    assert_eq!(inputs.num_inputs(), NUM_INPUTS);
    let mut compared = 0_u64;
    for mover in [Colour::White, Colour::Black] {
        for white in 0..64 {
            for black in (0..64).filter(|&black| black != white) {
                let kings = [Square::new(white), Square::new(black)];
                let own = |persp: Colour| kings[persp.index()];
                for colour in [Colour::White, Colour::Black] {
                    for kind in PieceType::ALL {
                        if kind == PieceType::King {
                            continue;
                        }
                        for index in (0..64).filter(|&i| i != white && i != black) {
                            let pieces = [
                                (Piece::WKing, kings[0]),
                                (Piece::BKing, kings[1]),
                                (Piece::new(colour, kind), Square::new(index)),
                            ];
                            let mut trainer = Vec::new();
                            inputs.map_features(&with_kings(pieces, mover), |stm, ntm| {
                                trainer.push((stm, ntm));
                            });
                            let mut engine = pieces.map(|(piece, sq)| {
                                let other = mover.flip();
                                (
                                    mirrored_feature_index(mover, own(mover), piece, sq),
                                    mirrored_feature_index(other, own(other), piece, sq),
                                )
                            });
                            trainer.sort_unstable();
                            engine.sort_unstable();
                            assert_eq!(trainer, engine, "{pieces:?}, {mover:?} to move");
                            compared += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(compared, 2 * 64 * 63 * 2 * 5 * 62);
}

/// The trainer is given the engine's own bucket table, and each king stands in every bucket on each
/// half. No other test here compares the buckets with the trainer.
#[test]
fn every_bucketed_feature_index_is_the_trainers() {
    let inputs = ChessBucketsMirrored::new(KING_BUCKET);
    assert_eq!(inputs.num_inputs(), KING_BUCKETS * NUM_INPUTS);
    let mut compared = 0_u64;
    for mover in [Colour::White, Colour::Black] {
        for white in 0..64 {
            for black in (0..64).filter(|&black| black != white) {
                let kings = [Square::new(white), Square::new(black)];
                let own = |persp: Colour| kings[persp.index()];
                for colour in [Colour::White, Colour::Black] {
                    for kind in PieceType::ALL {
                        if kind == PieceType::King {
                            continue;
                        }
                        for index in (0..64).filter(|&i| i != white && i != black) {
                            let pieces = [
                                (Piece::WKing, kings[0]),
                                (Piece::BKing, kings[1]),
                                (Piece::new(colour, kind), Square::new(index)),
                            ];
                            let mut trainer = Vec::new();
                            inputs.map_features(&with_kings(pieces, mover), |stm, ntm| {
                                trainer.push((stm, ntm));
                            });
                            let mut engine = pieces.map(|(piece, sq)| {
                                let other = mover.flip();
                                (
                                    bucketed_feature_index(mover, own(mover), piece, sq),
                                    bucketed_feature_index(other, own(other), piece, sq),
                                )
                            });
                            trainer.sort_unstable();
                            engine.sort_unstable();
                            assert_eq!(trainer, engine, "{pieces:?}, {mover:?} to move");
                            compared += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(compared, 2 * 64 * 63 * 2 * 5 * 62);
}
