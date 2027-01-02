// SPDX-License-Identifier: GPL-3.0-or-later

//! `feature_index` numbers the inputs of the network, and every trained net depends on exactly this
//! numbering:
//!
//! ```text
//! rel_colour = piece.colour ^ perspective       (0 = us)
//! rel_sq     = sq ^ (perspective == Black ? 56 : 0)
//! index      = rel_colour * 384 + piece_type * 64 + rel_sq
//! ```

use cadence_core::types::{Colour, Piece, Square};
use cadence_core::{
    KING_BUCKET, KING_BUCKETS, NUM_INPUTS, bucketed_feature_index, feature_index, king_bucket,
    mirrored_feature_index,
};

fn stated(persp: Colour, piece: Piece, sq: Square) -> usize {
    let rel_colour = piece.colour().index() ^ persp.index();
    let flip = if persp == Colour::Black { 56 } else { 0 };
    let rel_sq = sq.index() ^ flip;
    rel_colour * 384 + piece.piece_type().index() * 64 + rel_sq
}

#[test]
fn feature_index_is_the_stated_ordering_for_all_1536_inputs() {
    for persp in Colour::ALL {
        for piece in Piece::ALL {
            for sq in Square::all() {
                let got = feature_index(persp, piece, sq);
                assert_eq!(got, stated(persp, piece, sq), "{persp:?} {piece:?} {sq}");
                assert!(got < NUM_INPUTS);
            }
        }
    }
    assert_eq!(NUM_INPUTS, 768);
}

/// The mirror image of `sq`, left to right.
fn across(sq: Square) -> Square {
    Square::new((sq.index() ^ 7) as u8)
}

/// Works the bucket out without reading the table it checks: from the king's rank as its own side
/// counts it and, on the back rank, from how near the king is to the edge.
fn stated_bucket(persp: Colour, king: Square) -> usize {
    let rank = match persp {
        Colour::White => king.rank().index(),
        Colour::Black => 7 - king.rank().index(),
    };
    let edge = king.file().index().min(7 - king.file().index());
    match (rank, edge) {
        (0, 0 | 1) => 0,
        (0, _) => 1,
        (1, _) => 2,
        _ => 3,
    }
}

#[test]
fn the_bucket_table_is_the_stated_split_for_every_king() {
    assert_eq!(KING_BUCKETS, 4);
    assert_eq!(KING_BUCKET.iter().max(), Some(&(KING_BUCKETS - 1)));
    let mut kings = [0; KING_BUCKETS];
    for persp in Colour::ALL {
        for king in Square::all() {
            let got = king_bucket(persp, king);
            assert_eq!(got, stated_bucket(persp, king), "{persp:?} {king}");
            assert_eq!(got, king_bucket(persp, across(king)), "{persp:?} {king}");
            assert_eq!(
                got,
                king_bucket(persp.flip(), king.flip_vertical()),
                "{persp:?} {king}"
            );
            kings[got] += 1;
        }
    }
    assert_eq!(kings, [8, 8, 16, 96]);
}

/// No other test of this crate checks a mirrored or a bucketed index.
#[test]
fn the_mirrored_and_bucketed_indices_are_the_stated_ones_for_every_king() {
    for persp in Colour::ALL {
        for king in Square::all() {
            let bucket = stated_bucket(persp, king);
            for piece in Piece::ALL {
                for sq in Square::all() {
                    let seen = if king.index() % 8 > 3 { across(sq) } else { sq };
                    let want = stated(persp, piece, seen);
                    assert_eq!(
                        mirrored_feature_index(persp, king, piece, sq),
                        want,
                        "{persp:?} king {king} {piece:?} {sq}"
                    );
                    assert_eq!(
                        bucketed_feature_index(persp, king, piece, sq),
                        bucket * NUM_INPUTS + want,
                        "{persp:?} king {king} {piece:?} {sq}"
                    );
                }
            }
        }
    }
}
