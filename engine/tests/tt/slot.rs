// SPDX-License-Identifier: GPL-3.0-or-later

//! The slot codec and the mate scale.

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_core::types::PromoPiece;
use cadence_core::{Move, Square};
use cadence_engine::position::Position;
use cadence_engine::score::{self, MAX_EVAL, Score, mate_in, mated_in};
use cadence_engine::search::Limits;
use cadence_engine::tt::{self, Bound, Entry};

use super::{bench_position, table};
use crate::support::{self, Rng};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Both ends of every field, a promotion, the null move, and a pattern that is not a move.
fn packable() -> Vec<(Move, i16, u8, Bound)> {
    let moves = [
        Move::NULL,
        Move::new_quiet(Square::E2, Square::E4),
        Move::new_capture(Square::D5, Square::E4),
        Move::new_promotion(Square::A7, Square::A8, PromoPiece::Queen),
        Move::new_castle(Square::E1, Square::H1),
        Move::from_bits(u16::MAX),
    ];
    let scores = [0i16, 1, -1, 694, -694, i16::MAX, i16::MIN, 31_744, -31_744];
    let depths = [0u8, 1, 5, 127, 255];
    let bounds = [Bound::Lower, Bound::Upper, Bound::Exact];
    let mut out = Vec::new();
    for &mv in &moves {
        for &score in &scores {
            for &depth in &depths {
                for &bound in &bounds {
                    out.push((mv, score, depth, bound));
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// The slot codec
// ---------------------------------------------------------------------------

#[test]
fn an_entry_round_trips_through_the_two_words() {
    let mut rng = Rng::new(0x7A11_0C10);
    let mut checked = 0;
    for (mv, score, depth, bound) in packable() {
        for age in [0u8, 1, 31, 63] {
            let key = rng.next_u64();
            let entry = Entry::new(mv, score, depth, bound, age, false);
            let word1 = entry.to_bits();
            let word0 = key ^ word1;
            let hit = tt::verify(word0, word1, key)
                .unwrap_or_else(|| panic!("{mv:?} {score} {depth} {bound:?} did not verify"));
            assert_eq!(hit.mv, mv);
            assert_eq!(hit.score, score);
            assert_eq!(hit.depth, depth);
            assert_eq!(hit.bound, bound);
            checked += 1;
        }
    }
    assert_eq!(checked, packable().len() * 4);
    assert!(checked >= 1000, "only {checked} packings checked");
}

/// An entry stored without a static evaluation leaves the field above the flag zero, which reads as
/// none.
#[test]
fn the_unused_bits_of_a_slot_are_zero() {
    for (mv, score, depth, bound) in packable() {
        for age in 0..64u8 {
            for pv in [false, true] {
                let bits = Entry::new(mv, score, depth, bound, age, pv).to_bits();
                assert_eq!(
                    bits >> 49,
                    0,
                    "{mv:?} {score} {depth} {bound:?} age {age} {pv}"
                );
            }
        }
    }
}

/// The static evaluation comes back as stored where it is in reach of the field, and as none past
/// it, from an entry and through a table.
#[test]
fn a_static_evaluation_round_trips_and_one_out_of_reach_reads_as_none() {
    let max = tt::MAX_STORED_EVAL;
    for (mv, score, depth, bound) in packable() {
        let entry = Entry::new(mv, score, depth, bound, 5, true);
        for eval in [-max, -1, 0, 1, max] {
            let hit = entry
                .with_eval(eval)
                .decode()
                .expect("a stored entry decodes");
            assert_eq!(hit.eval, i16::try_from(eval).ok(), "{eval}");
            assert_eq!((hit.mv, hit.score, hit.depth), (mv, score, depth));
        }
        for eval in [-max - 1, max + 1, MAX_EVAL] {
            assert_eq!(entry.with_eval(eval).decode().and_then(|h| h.eval), None);
        }
    }
    let t = table(1);
    let key = 0x2545_F491_4F6C_DD1D;
    t.store_with_eval(key, Move::NULL, 10, 4, Bound::Exact, false, Some(-123));
    assert_eq!(t.probe(key).and_then(|h| h.eval), Some(-123));
    t.store(key, Move::NULL, 10, 5, Bound::Exact, false);
    assert_eq!(t.probe(key).and_then(|h| h.eval), None);
}

/// A node the next iteration visits again takes its static evaluation from the table, under the net
/// and under the handcrafted evaluation; a debug build reads the board again at each and fails on a
/// difference.
#[test]
fn a_node_visited_again_takes_its_static_evaluation_from_the_table() {
    let fen = "r1bqkb1r/pppp1ppp/2n2n2/4p3/2B1P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 4 4";
    let board = || Board::from_fen(fen).expect("the FEN parses");
    for mut pos in [bench_position(fen), Position::new(board())] {
        let stop = AtomicBool::new(false);
        let t = table(16);
        let mut s = support::search(Limits::depth(7), &stop, &t);
        s.run(&mut pos, &mut Vec::new());
        assert!(
            s.table_evals() > 0,
            "no evaluation taken from the table, {} read",
            s.static_evals()
        );
    }
}

/// Bit 48 alone, so the fifteen above it stay whole for a field that needs them.
#[test]
fn the_pv_flag_is_bit_48_and_round_trips() {
    for (mv, score, depth, bound) in packable() {
        for age in [0u8, 1, 31, 63] {
            let off = Entry::new(mv, score, depth, bound, age, false);
            let on = Entry::new(mv, score, depth, bound, age, true);
            assert_eq!(
                on.to_bits() ^ off.to_bits(),
                1 << 48,
                "{mv:?} {score} {depth} {bound:?}"
            );
            let off = off.decode().expect("a stored entry decodes");
            let on = on.decode().expect("a stored entry decodes");
            assert!(
                on.pv && !off.pv,
                "{mv:?} {score} {depth} {bound:?} age {age}"
            );
            assert_eq!(
                (on.mv, on.score, on.depth, on.bound),
                (off.mv, off.score, off.depth, off.bound)
            );
        }
    }
    // The bound still decides: the flag alone is an untouched slot.
    assert!(Entry::from_bits(1 << 48).decode().is_none());
}

/// Two writes' words combined are what a race produces, so this is testable without one; every
/// single-bit corruption of an intact pair must miss too.
#[test]
fn a_torn_read_is_rejected() {
    let mut rng = Rng::new(0xB01D_FACE);
    let samples = packable();
    let mut mixed = 0;
    let mut flipped = 0;
    for i in 0..400 {
        let (mv_a, sc_a, d_a, b_a) = samples[rng.below(samples.len())];
        let (mv_b, sc_b, d_b, b_b) = samples[rng.below(samples.len())];
        let (key_a, key_b) = (rng.next_u64(), rng.next_u64());
        let data_a = Entry::new(mv_a, sc_a, d_a, b_a, 3, false).to_bits();
        let data_b = Entry::new(mv_b, sc_b, d_b, b_b, 4, true).to_bits();
        let (word0_a, word0_b) = (key_a ^ data_a, key_b ^ data_b);

        // Without this the rest passes against a `verify` that always says no.
        assert!(tt::verify(word0_a, data_a, key_a).is_some());
        assert!(tt::verify(word0_b, data_b, key_b).is_some());

        if key_a ^ data_a != key_b ^ data_b {
            assert!(
                tt::verify(word0_a, data_b, key_a).is_none(),
                "a torn read verified against key A"
            );
            assert!(
                tt::verify(word0_b, data_a, key_b).is_none(),
                "a torn read verified against key B"
            );
            mixed += 1;
        }

        // Every single-bit flip of either word, on the first few samples:
        // 128 corruptions each, all of which must miss.
        if i < 8 {
            for bit in 0..64 {
                assert!(
                    tt::verify(word0_a ^ (1 << bit), data_a, key_a).is_none(),
                    "bit {bit} of the key word survived"
                );
                assert!(
                    tt::verify(word0_a, data_a ^ (1 << bit), key_a).is_none(),
                    "bit {bit} of the data word survived"
                );
                flipped += 2;
            }
        }
    }
    assert_eq!(mixed, 400, "some pairs were not distinguishable");
    assert_eq!(flipped, 8 * 128);
}

/// The bound field is zero, and zero is not a bound.
#[test]
fn an_untouched_slot_is_never_a_hit() {
    let mut rng = Rng::new(0x0E11_0000);
    assert_eq!(Entry::EMPTY.to_bits(), 0);
    assert!(Entry::EMPTY.decode().is_none());
    assert!(
        tt::verify(0, 0, 0).is_none(),
        "the zero key hit an empty slot"
    );
    for _ in 0..1000 {
        assert!(tt::verify(0, 0, rng.next_u64()).is_none());
    }
    let empty = table(1);
    for _ in 0..1000 {
        assert!(empty.probe(rng.next_u64()).is_none());
    }
}

// ---------------------------------------------------------------------------
// The mate scale
// ---------------------------------------------------------------------------

/// Stored at the root's scale it would report a mate that never arrives.
#[test]
fn a_mate_score_is_stored_relative_to_its_node() {
    let mut checked = 0;
    for ply in 0..16usize {
        for distance in 1..16usize {
            let winning = mate_in(ply + distance);
            let stored = score::to_tt(winning, ply);
            assert_eq!(
                Score::from(stored),
                mate_in(distance),
                "mate_in({}) at ply {ply}",
                ply + distance
            );
            for reader in 0..16usize {
                assert_eq!(score::from_tt(stored, reader), mate_in(reader + distance));
            }

            let losing = mated_in(ply + distance);
            let stored = score::to_tt(losing, ply);
            assert_eq!(Score::from(stored), mated_in(distance));
            for reader in 0..16usize {
                assert_eq!(score::from_tt(stored, reader), mated_in(reader + distance));
            }
            checked += 1;
        }
    }
    assert_eq!(checked, 16 * 15);
}

#[test]
fn an_evaluation_passes_through_the_table_unchanged() {
    for score in [0, 1, -1, 25, -694, MAX_EVAL, -MAX_EVAL, MAX_EVAL - 1] {
        for ply in [0usize, 1, 7, 64, 255] {
            let stored = score::to_tt(score, ply);
            assert_eq!(Score::from(stored), score, "{score} at ply {ply}");
            assert_eq!(score::from_tt(stored, ply), score);
        }
    }
}
