// SPDX-License-Identifier: GPL-3.0-or-later

//! A key of zero would leave its piece out of the position's key, and two equal keys would give
//! different positions the same one. Ordinary perft would show neither, because it uses no keys,
//! and the transposition table would return the wrong entry without any sign.

use cadence_core::castling::CastlingRights;
use cadence_core::types::{File, Piece, Square};
use cadence_core::zobrist;

fn all_keys() -> Vec<(String, u64)> {
    let mut out = Vec::with_capacity(793);
    for p in Piece::ALL {
        for sq in Square::all() {
            out.push((format!("{p:?} on {sq}"), zobrist::piece(p, sq)));
        }
    }
    out.push(("side".to_string(), zobrist::side()));
    for bits in 0..16u8 {
        out.push((
            format!("castling {bits:04b}"),
            zobrist::castling(CastlingRights::from_bits(bits)),
        ));
    }
    for f in File::ALL {
        out.push((format!("ep {}", f.to_char()), zobrist::ep(f)));
    }
    assert_eq!(out.len(), 768 + 1 + 16 + 8);
    out
}

#[test]
fn every_key_is_non_zero() {
    for (name, key) in all_keys() {
        assert_ne!(key, 0, "{name} has a zero key");
    }
}

#[test]
fn every_key_is_distinct() {
    let keys = all_keys();
    let mut seen = std::collections::HashMap::new();
    for (name, key) in &keys {
        if let Some(other) = seen.insert(*key, name.clone()) {
            panic!("{name} and {other} share the key 0x{key:016x}");
        }
    }
    assert_eq!(seen.len(), keys.len());
}

#[test]
fn keys_are_stable_and_typed() {
    assert_eq!(
        zobrist::piece(Piece::WPawn, Square::E4),
        zobrist::piece(Piece::WPawn, Square::E4)
    );
    assert_ne!(
        zobrist::piece(Piece::WPawn, Square::E4),
        zobrist::piece(Piece::BPawn, Square::E4)
    );
    assert_ne!(
        zobrist::piece(Piece::WPawn, Square::E4),
        zobrist::piece(Piece::WPawn, Square::E5)
    );
    assert_eq!(zobrist::side(), zobrist::side());
    assert_eq!(
        zobrist::castling(CastlingRights::ALL),
        zobrist::castling(CastlingRights::from_bits(0b1111))
    );
    assert_ne!(
        zobrist::castling(CastlingRights::NONE),
        zobrist::castling(CastlingRights::ALL)
    );
    assert_ne!(zobrist::ep(File::A), zobrist::ep(File::H));
    // A broken generator that only counted up would still give different keys, but their high
    // halves would hardly vary.
    let keys = all_keys();
    let high_halves: std::collections::HashSet<u32> =
        keys.iter().map(|(_, k)| (*k >> 32) as u32).collect();
    assert!(
        high_halves.len() > keys.len() / 2,
        "high halves barely vary"
    );
    assert!(
        keys.iter().all(|(_, k)| *k > 1 << 32),
        "a key with an empty high half"
    );
}

/// Any change to the random generator, its seed or the order in which these keys are drawn changes
/// this number. The keys for Chess960 rooks are drawn last and are not counted here, so a change to
/// those alone would not show.
#[test]
fn the_keys_are_the_ones_every_build_has_drawn() {
    let fold = all_keys()
        .iter()
        .fold(0u64, |acc, (_, k)| acc.rotate_left(5) ^ k);
    assert_eq!(fold, 0x7783_5b29_2791_1031, "fold {fold:#018x}");
}
