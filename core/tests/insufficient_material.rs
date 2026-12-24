// SPDX-License-Identifier: GPL-3.0-or-later

//! Each position is also tried turned over, which puts every piece on a square of the other colour.
//! That tests both halves of the rule that bishops all on one colour of square cannot mate.

use cadence_core::position::Board;

/// No sequence of legal moves mates in any of these.
const DEAD: &[&str] = &[
    "8/8/8/4k3/8/8/8/4K3 w - - 0 1",
    "8/8/8/4k3/8/8/8/2N1K3 w - - 0 1",
    "8/8/8/4k3/8/8/8/2B1K3 b - - 0 1",
    "8/8/2n5/4k3/8/8/8/4K3 w - - 0 1",
    "8/8/2b5/4k3/8/8/8/4K3 w - - 0 1",
    // Any number of bishops, on either side, all on dark squares.
    "7b/8/8/4B3/8/2B5/8/B3K2k w - - 0 1",
    "8/8/8/4b3/8/8/8/B3K2k w - - 0 1",
    // The same on light squares.
    "6b1/8/8/8/8/3B4/8/1B2K2k b - - 0 1",
];

/// A mate exists in every one of these, whether or not either side can force it.
const LIVE: &[&str] = &[
    "8/8/8/4k3/8/8/4P3/4K3 w - - 0 1",
    "8/8/8/4k3/8/8/8/R3K3 w - - 0 1",
    "8/8/8/4k3/8/8/8/Q3K3 w - - 0 1",
    // Knight against knight, and bishop against knight: mate is possible if the losing side helps.
    "8/8/2n5/4k3/8/8/8/2N1K3 w - - 0 1",
    "8/8/2n5/4k3/8/8/8/2B1K3 w - - 0 1",
    // Two knights cannot force mate, but mate is still possible.
    "8/8/8/4k3/8/8/8/1NN1K3 w - - 0 1",
    // Bishops on both colours of square, held by one side and then shared between the two.
    "8/8/8/4k3/8/8/8/BB2K3 w - - 0 1",
    "8/8/8/4k3/8/8/8/Bb2K3 w - - 0 1",
    // A bishop with a knight, and then one bishop each on opposite colours of square.
    "8/8/8/4k3/8/8/8/B1N1K3 w - - 0 1",
    "8/8/8/1b2k3/8/8/8/B3K3 w - - 0 1",
    "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
];

/// Leaves out any castling rights and en passant square, because `is_insufficient_material` reads
/// only the pieces.
fn mirror(fen: &str) -> String {
    let mut fields = fen.split(' ');
    let placement: Vec<String> = fields
        .next()
        .expect("placement")
        .split('/')
        .rev()
        .map(|rank| {
            rank.chars()
                .map(|c| {
                    if c.is_ascii_uppercase() {
                        c.to_ascii_lowercase()
                    } else {
                        c.to_ascii_uppercase()
                    }
                })
                .collect()
        })
        .collect();
    let side = if fields.next() == Some("w") { "b" } else { "w" };
    format!("{} {side} - - 0 1", placement.join("/"))
}

fn read(fen: &str) -> bool {
    Board::from_fen(fen)
        .unwrap_or_else(|e| panic!("{fen}: {e:?}"))
        .is_insufficient_material()
}

#[test]
fn the_dead_positions_are_recognised_both_ways_round() {
    for fen in DEAD {
        assert!(read(fen), "{fen}");
        assert!(read(&mirror(fen)), "mirrored {fen}");
    }
}

#[test]
fn a_position_with_a_mate_in_it_is_not() {
    for fen in LIVE {
        assert!(!read(fen), "{fen}");
        assert!(!read(&mirror(fen)), "mirrored {fen}");
    }
}
