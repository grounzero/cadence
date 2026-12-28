// SPDX-License-Identifier: GPL-3.0-or-later

//! Two Chess960 positions can have the same pieces and the same rights and still castle with
//! different rooks, so the key must say which rook. A rook on its standard file adds nothing to the
//! key, so positions from ordinary chess need only the rights.

mod support;

use cadence_core::types::File;
use cadence_core::{CastlingRights, START_FEN, Square, zobrist};
use support::board;

/// White may castle queenside with the a1 rook here, and with the b1 rook in `WITH_B`.
const WITH_A: &str = "4k3/8/8/8/8/8/8/RR2K3 w A - 0 1";
const WITH_B: &str = "4k3/8/8/8/8/8/8/RR2K3 w B - 0 1";

#[test]
fn rights_held_by_different_rooks_are_different_keys() {
    let (a, b) = (board(WITH_A), board(WITH_B));
    assert_eq!(a.recompute_key(), a.key());
    assert_eq!(b.recompute_key(), b.key());
    assert_ne!(a.key(), b.key());
}

#[test]
fn a_rook_key_is_zero_on_the_standard_file_alone() {
    let mut seen = Vec::new();
    for right in 0..4 {
        let standard = if right % 2 == 0 { File::H } else { File::A };
        for file in File::ALL {
            let key = zobrist::castling_rook(right, file);
            assert_eq!(key == 0, file == standard, "right {right}, file {file:?}");
            if key != 0 {
                seen.push(key);
            }
        }
    }
    let count = seen.len();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), count, "two rook keys are equal");
}

#[test]
fn a_standard_layout_keys_its_rights_alone() {
    let b = board(START_FEN);
    let mut expected = zobrist::castling(CastlingRights::ALL);
    for sq in Square::all() {
        if let Some(p) = b.piece_at(sq) {
            expected ^= zobrist::piece(p, sq);
        }
    }
    assert_eq!(b.key(), expected);
}
