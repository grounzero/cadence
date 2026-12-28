// SPDX-License-Identifier: GPL-3.0-or-later

//! When in check, an en passant capture is legal only if it leaves the king safe: it takes the
//! checking pawn, or it lands between the checking piece and the king. The second can only come
//! from a FEN and never from a game, but `from_fen` accepts it.

mod support;

use cadence_core::position::Board;
use cadence_core::{FenStyle, Move, generate_legal};
use support::naive;

/// In each position Black is in check. The other two fields say what gives the check and whether
/// the en passant capture `e4d3` is legal.
const CASES: [(&str, &str, bool); 5] = [
    ("8/8/8/4k3/3Pp3/8/8/4K3 b - d3 0 1", "the pushed pawn", true),
    (
        "8/8/k7/8/3Pp3/8/8/4KB2 b - d3 0 1",
        "a bishop through d3",
        true,
    ),
    (
        "8/8/8/8/3Pp3/k6R/8/4K3 b - d3 0 1",
        "a rook through d3",
        true,
    ),
    (
        "R7/8/8/8/3Pp3/k7/8/4K3 b - d3 0 1",
        "a rook on the file",
        false,
    ),
    ("8/8/8/8/3Pp3/1k6/8/N3K3 b - d3 0 1", "a knight", false),
];

#[test]
fn a_capture_in_check_is_generated_exactly_when_it_leaves_the_king_safe() {
    for (fen, checker, legal) in CASES {
        let board = Board::from_fen(fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
        assert!(board.in_check(), "{fen}: not in check");
        let capture = |moves: &[Move]| {
            moves
                .iter()
                .any(|m| m.is_en_passant() && m.to_uci_chess960() == "e4d3")
        };
        let fast = capture(generate_legal(&board).as_slice());
        let slow = capture(naive::legal(&board).as_slice());
        assert_eq!(
            slow,
            legal,
            "the oracle, checked by {checker}: {}",
            board.to_fen(FenStyle::Shredder)
        );
        assert_eq!(fast, legal, "checked by {checker}: {fen}");
    }
}
