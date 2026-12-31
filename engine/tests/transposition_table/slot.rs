// SPDX-License-Identifier: GPL-3.0-or-later

//! How an entry is packed into its two words, and how a mate score is stored so that it reads
//! correctly at any ply.

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_core::types::PromoPiece;
use cadence_core::{Move, Square};
use cadence_engine::position::Position;
use cadence_engine::score::{self, MAX_EVAL, mate_in, mated_in, points};
use cadence_engine::search::Limits;
use cadence_engine::transposition_table::{self, Bound, Entry, StoredScore};

use super::{bench_position, table};
use crate::support::{self, Rng};

/// Both ends of every field, with a promotion, the null move, and bits that are no move at all.
fn packable() -> Vec<(Move, StoredScore, u8, Bound)> {
    let moves = [
        Move::NULL,
        Move::new_quiet(Square::E2, Square::E4),
        Move::new_capture(Square::D5, Square::E4),
        Move::new_promotion(Square::A7, Square::A8, PromoPiece::Queen),
        Move::new_castle(Square::E1, Square::H1),
        Move::from_bits(u16::MAX),
    ];
    let scores =
        [0i16, 1, -1, 694, -694, i16::MAX, i16::MIN, 31_744, -31_744].map(StoredScore::from_bits);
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

#[test]
fn an_entry_round_trips_through_the_two_words() {
    let mut rng = Rng::new(0x7A11_0C10);
    let mut checked = 0;
    for (mv, score, depth, bound) in packable() {
        for age in [0u8, 1, 31, 63] {
            let key = rng.next_u64();
            let entry = Entry::new(mv, score, depth, bound, age);
            let word1 = entry.to_bits();
            let word0 = key ^ word1;
            let hit = transposition_table::verify(word0, word1, key)
                .unwrap_or_else(|| panic!("{mv:?} {score:?} {depth} {bound:?} did not verify"));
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

/// An entry stored with no static evaluation must leave these bits at zero, because zero is how a
/// reader knows that there is none.
#[test]
fn the_unused_bits_of_a_slot_are_zero() {
    for (mv, score, depth, bound) in packable() {
        for age in 0..64u8 {
            let bits = Entry::new(mv, score, depth, bound, age).to_bits();
            assert_eq!(
                bits >> 48,
                0,
                "{mv:?} {score:?} {depth} {bound:?} age {age}"
            );
        }
    }
}

/// An evaluation too large for its field must read as none, and not as some other number.
#[test]
fn a_static_evaluation_round_trips_and_one_out_of_reach_reads_as_none() {
    let max = transposition_table::MAX_STORED_EVAL;
    for (mv, score, depth, bound) in packable() {
        let entry = Entry::new(mv, score, depth, bound, 5);
        for eval in [-max, -1, 0, 1, max] {
            let hit = entry
                .with_eval(eval)
                .decode()
                .expect("a stored entry decodes");
            assert_eq!(hit.eval, i16::try_from(eval).ok(), "{eval}");
            assert_eq!((hit.mv, hit.score, hit.depth), (mv, score, depth));
        }
        for eval in [-max - 1, max + 1, score::value(MAX_EVAL)] {
            assert_eq!(entry.with_eval(eval).decode().and_then(|h| h.eval), None);
        }
    }
    let t = table(1);
    let key = 0x2545_F491_4F6C_DD1D;
    let score = StoredScore::at(points(10), 0);
    t.store_with_eval(key, Move::NULL, score, 4, Bound::Exact, Some(-123));
    assert_eq!(t.probe(key).and_then(|h| h.eval), Some(-123));
    t.store(key, Move::NULL, 10, 5, Bound::Exact);
    assert_eq!(t.probe(key).and_then(|h| h.eval), None);
}

/// A debug build also works out the evaluation from the board each time it is taken from the table,
/// and fails where the two differ.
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

/// A torn read is one word from each of two writes, which is what a race between threads leaves, so
/// it can be built here without a race. A change to any single bit must be refused too.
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
        let data_a = Entry::new(mv_a, sc_a, d_a, b_a, 3).to_bits();
        let data_b = Entry::new(mv_b, sc_b, d_b, b_b, 4).to_bits();
        let (word0_a, word0_b) = (key_a ^ data_a, key_b ^ data_b);

        // Without this the rest would pass against a `verify` that always refuses.
        assert!(transposition_table::verify(word0_a, data_a, key_a).is_some());
        assert!(transposition_table::verify(word0_b, data_b, key_b).is_some());

        if key_a ^ data_a != key_b ^ data_b {
            assert!(
                transposition_table::verify(word0_a, data_b, key_a).is_none(),
                "a torn read verified against key A"
            );
            assert!(
                transposition_table::verify(word0_b, data_a, key_b).is_none(),
                "a torn read verified against key B"
            );
            mixed += 1;
        }

        if i < 8 {
            for bit in 0..64 {
                assert!(
                    transposition_table::verify(word0_a ^ (1 << bit), data_a, key_a).is_none(),
                    "bit {bit} of the key word survived"
                );
                assert!(
                    transposition_table::verify(word0_a, data_a ^ (1 << bit), key_a).is_none(),
                    "bit {bit} of the data word survived"
                );
                flipped += 2;
            }
        }
    }
    assert_eq!(mixed, 400, "some pairs were not distinguishable");
    assert_eq!(flipped, 8 * 128);
}

/// An empty slot is all zeros, and zero is no bound, which is how it is told from an entry.
#[test]
fn an_untouched_slot_is_never_a_hit() {
    let mut rng = Rng::new(0x0E11_0000);
    assert_eq!(Entry::EMPTY.to_bits(), 0);
    assert!(Entry::EMPTY.decode().is_none());
    assert!(
        transposition_table::verify(0, 0, 0).is_none(),
        "the zero key hit an empty slot"
    );
    for _ in 0..1000 {
        assert!(transposition_table::verify(0, 0, rng.next_u64()).is_none());
    }
    let empty = table(1);
    for _ in 0..1000 {
        assert!(empty.probe(rng.next_u64()).is_none());
    }
}

/// A mate kept at its distance from the root would be wrong at any other ply, and would promise a
/// mate that never comes.
#[test]
fn a_mate_score_is_stored_relative_to_its_node() {
    let mut checked = 0;
    for ply in 0..16usize {
        for distance in 1..16usize {
            let winning = mate_in(ply + distance);
            let stored = score::to_tt(winning, ply);
            assert_eq!(
                points(i32::from(stored)),
                mate_in(distance),
                "mate_in({}) at ply {ply}",
                ply + distance
            );
            for reader in 0..16usize {
                assert_eq!(score::from_tt(stored, reader), mate_in(reader + distance));
            }

            let losing = mated_in(ply + distance);
            let stored = score::to_tt(losing, ply);
            assert_eq!(points(i32::from(stored)), mated_in(distance));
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
    for score in [
        points(0),
        points(1),
        points(-1),
        points(25),
        points(-694),
        MAX_EVAL,
        -MAX_EVAL,
        score::below(MAX_EVAL),
    ] {
        for ply in [0usize, 1, 7, 64, 255] {
            let stored = score::to_tt(score, ply);
            assert_eq!(points(i32::from(stored)), score, "{score} at ply {ply}");
            assert_eq!(score::from_tt(stored, ply), score);
        }
    }
}
