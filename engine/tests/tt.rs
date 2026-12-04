// SPDX-License-Identifier: GPL-3.0-or-later

//! A table has no oracle: every wrong version plays legal chess. The load-bearing gates are that a
//! torn read fails validation, that a repeated search is cheaper on a warm table, and that `bench`
//! clears between positions.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_core::types::PromoPiece;
use cadence_core::{Move, Square, generate_legal};
use cadence_engine::position::Position;
use cadence_engine::score::{self, MAX_EVAL, Score, mate_in, mated_in};
use cadence_engine::search::Limits;
use cadence_engine::tt::{self, Bound, Entry, Table};
use cadence_engine::{
    bench,
    uci::{DEFAULT_THREADS, MAX_THREADS, Session},
};
use cadence_nnue::AnyNetwork;
use cadence_nnue::net::EMBEDDED;
use support::Rng;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn search_with(board: &mut Position, depth: u32, tt: &Table) -> (Move, Score, u64) {
    let stop = AtomicBool::new(false);
    let mut sink = Vec::new();
    let mut s = support::search(Limits::depth(depth), &stop, tt);
    let best = s.run(board, &mut sink);
    (best, s.score(), s.nodes())
}

/// With the reduction for a missing table move set to zero, since it would shorten every node of
/// the arm with no table.
fn nodes_without_iir(board: &mut Position, depth: u32, tt: &Table) -> u64 {
    let stop = AtomicBool::new(false);
    let mut s = support::search(Limits::depth(depth), &stop, tt);
    s.set_iir_reduction(0);
    s.run(board, &mut Vec::new());
    s.nodes()
}

/// The position as the bench builds it, scored by the net the build ships where it ships one.
fn bench_position(fen: &str) -> Position {
    let board = Board::from_fen(fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
    match AnyNetwork::shipped(EMBEDDED) {
        Some(net) => Position::with_net(board, net.expect("the shipped net loads")),
        None => Position::new(board),
    }
}

fn table(mb: usize) -> Table {
    Table::new(mb).unwrap_or_else(|| panic!("a {mb} MB table"))
}

/// The search with no table at all, the baseline for what the table changes.
fn no_table() -> Table {
    Table::with_buckets(0).expect("a table of no buckets")
}

/// Not the corpus: at depth three nothing transposes, and at `GATE_DEPTH` Kiwipete is 2.3 billion
/// nodes. Endgame seeds make transpositions dense and trees small; the DFRC arrays put the castling
/// half of the key in the gate.
fn gate_fens() -> Vec<String> {
    let mut out: Vec<String> = support::ENDGAME_FENS
        .iter()
        .map(|f| (*f).to_string())
        .collect();
    out.push(support::standard_fen("startpos"));
    out.push(support::standard_fen("pos3"));
    let arrays = support::dfrc_arrays();
    out.push(arrays.first().expect("a DFRC array").2.clone());
    out.push(arrays.last().expect("a DFRC array").2.clone());
    // A position neither side can win ends every line at once, so a table has nothing to save.
    out.retain(|f| !support::position(f).is_insufficient_material());
    out
}

const GATE_DEPTH: u32 = 7;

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

// ---------------------------------------------------------------------------
// Sizing, and the option that sets it
// ---------------------------------------------------------------------------

#[test]
fn the_table_is_the_size_it_was_asked_for() {
    let mut sizes = Vec::new();
    for mb in [1usize, 2, 16, 48, 64] {
        let t = table(mb);
        assert_eq!(t.bytes(), mb << 20, "{mb} MB");
        assert_eq!(t.buckets(), (mb << 20) / 64, "{mb} MB");
        sizes.push(t.bytes());
    }
    // Not rounded down to a power of two: 48 is 48, not 32.
    assert_eq!(sizes[3], 48 << 20);
    sizes.dedup();
    assert_eq!(sizes.len(), 5, "two sizes allocated the same table");
    assert_eq!(no_table().bytes(), 0);
}

/// An ignored advertised option is worse than an absent one: the preset naming a size then means
/// nothing.
#[test]
fn the_hash_option_changes_the_allocation() {
    let mut s = Session::new();
    assert_eq!(
        s.tt().bytes(),
        tt::DEFAULT_HASH_MB << 20,
        "a fresh session is not at the declared default"
    );
    let mut seen = Vec::new();
    for mb in [1usize, 64, 16, 48] {
        s.handle_line(&format!("setoption name Hash value {mb}"));
        assert_eq!(s.tt().bytes(), mb << 20, "Hash {mb} did not take effect");
        seen.push(s.tt().bytes());
    }
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), 4, "the four sizes were not four allocations");

    // Out of range is clamped, not obeyed and not refused.
    s.handle_line("setoption name Hash value 0");
    assert_eq!(s.tt().bytes(), tt::MIN_HASH_MB << 20);
    // Read at the clamp: the largest table is more than a test machine holds.
    assert_eq!(Table::clamped_mb(tt::MAX_HASH_MB + 1), tt::MAX_HASH_MB);
    assert_eq!(Table::clamped_mb(usize::MAX), tt::MAX_HASH_MB);

    // Nonsense leaves the table alone.
    s.handle_line("setoption name Hash value 8");
    s.handle_line("setoption name Hash value banana");
    assert_eq!(s.tt().bytes(), 8 << 20);
    // The name is matched without regard to case, as UCI names are.
    s.handle_line("setoption name hash value 2");
    assert_eq!(s.tt().bytes(), 2 << 20);
}

/// `fastchess` warns once a game for an undeclared option it was told to set, and the `OpenBench`
/// presets set both.
#[test]
fn uci_declares_hash_and_threads() {
    let out = support::talk("uci\nquit\n");
    let expected = [
        format!(
            "option name Hash type spin default {} min {} max {}",
            tt::DEFAULT_HASH_MB,
            tt::MIN_HASH_MB,
            tt::MAX_HASH_MB
        ),
        format!("option name Threads type spin default {DEFAULT_THREADS} min 1 max {MAX_THREADS}"),
    ];
    let uciok = out.lines().position(|l| l == "uciok").expect("uciok");
    for line in &expected {
        let at = out
            .lines()
            .position(|l| l == line)
            .unwrap_or_else(|| panic!("no `{line}` in {out:?}"));
        assert!(at < uciok, "`{line}` came after uciok");
    }
    // The preset's values are the ones that must work.
    for mb in [16, 64] {
        let out = support::talk(&format!(
            "uci\nsetoption name Hash value {mb}\nsetoption name Threads value 1\nisready\nquit\n"
        ));
        assert!(out.contains("readyok"), "{out:?}");
    }
}

/// The largest table is far more than a test machine has free, so on Linux it is refused before
/// any of it is allocated, with the free memory named and the table kept.
#[cfg(target_os = "linux")]
#[test]
fn a_hash_far_beyond_free_memory_is_refused_with_the_reason() {
    let out = support::talk(&format!(
        "setoption name Hash value {}\nisready\nquit\n",
        tt::MAX_HASH_MB
    ));
    let refusal = out
        .lines()
        .find(|l| l.starts_with("info string setoption Hash: "))
        .unwrap_or_else(|| panic!("no refusal in {out:?}"));
    let kept = format!("keeping {} MB", tt::DEFAULT_HASH_MB);
    assert!(
        refusal.contains(" MB free") && refusal.ends_with(&kept),
        "{refusal}"
    );
    assert!(out.contains("readyok"), "{out:?}");
}

#[test]
fn threads_is_stored_clamped_and_case_insensitive() {
    let mut s = Session::new();
    assert_eq!(s.threads(), DEFAULT_THREADS);

    s.handle_line("setoption name Threads value 4");
    assert_eq!(s.threads(), 4);
    s.handle_line("setoption name Threads value 0");
    assert_eq!(s.threads(), 1);
    s.handle_line(&format!("setoption name Threads value {}", MAX_THREADS + 1));
    assert_eq!(s.threads(), MAX_THREADS);

    s.handle_line("setoption name Threads value 7");
    s.handle_line("setoption name Threads value banana");
    assert_eq!(s.threads(), 7);
    s.handle_line("setoption name threads value 2");
    assert_eq!(s.threads(), 2);
}

// ---------------------------------------------------------------------------
// Replacement and aging
// ---------------------------------------------------------------------------

/// Everything lands in the same four slots, which makes the replacement scheme observable.
fn one_bucket() -> Table {
    Table::with_buckets(1).expect("a one-bucket table")
}

/// A table returning whatever is in the bucket is deterministic, so the repeatability gates below
/// would not notice it.
#[test]
fn a_probe_returns_only_what_was_stored_for_that_key() {
    // A small table and many keys, so buckets are contended and a probe
    // that trusted the bucket would answer constantly.
    let t = Table::with_buckets(64).expect("a 64-bucket table");
    t.new_search();
    let mut rng = Rng::new(0xC0FF_EE00);
    let keys: Vec<u64> = (0..2000).map(|_| rng.next_u64()).collect();
    // The depth is a function of the key, so a result found under the
    // wrong key names itself.
    let depth_of = |key: u64| -> u8 { (key % 200) as u8 + 1 };
    for &key in &keys {
        t.store(key, Move::NULL, 0, depth_of(key), Bound::Exact, false);
    }
    let mut hits = 0;
    for &key in &keys {
        if let Some(hit) = t.probe(key) {
            assert_eq!(
                hit.depth,
                depth_of(key),
                "a probe for one key returned another key's result"
            );
            hits += 1;
        }
    }
    assert!(
        hits >= 64,
        "only {hits} of 2000 keys were still there, so nothing was probed"
    );
    // And keys that were never stored must miss, whatever the buckets hold.
    let mut wrong = 0;
    for _ in 0..2000 {
        if t.probe(rng.next_u64()).is_some() {
            wrong += 1;
        }
    }
    assert_eq!(
        wrong, 0,
        "{wrong} keys that were never stored found a result"
    );
}

#[test]
fn a_bucket_holds_four_results_at_once() {
    let t = one_bucket();
    t.new_search();
    let keys: Vec<u64> = (1..=4).map(|i| i * 0x0123_4567_89AB_CDEF).collect();
    for (i, &key) in keys.iter().enumerate() {
        t.store(key, Move::NULL, 10, 4 + i as u8, Bound::Exact, false);
    }
    for (i, &key) in keys.iter().enumerate() {
        let hit = t
            .probe(key)
            .unwrap_or_else(|| panic!("key {i} was evicted from a bucket with room"));
        assert_eq!(hit.depth, 4 + i as u8);
    }
}

/// The deep results are the expensive ones.
#[test]
fn the_shallowest_slot_is_the_one_replaced() {
    let t = one_bucket();
    t.new_search();
    let keys: Vec<u64> = (1..=4).map(|i| i * 0x0123_4567_89AB_CDEF).collect();
    let depths = [9u8, 3, 7, 5];
    for (&key, &depth) in keys.iter().zip(&depths) {
        t.store(key, Move::NULL, 10, depth, Bound::Exact, false);
    }
    let newcomer = 0xFEED_FACE_CAFE_BEEF;
    t.store(newcomer, Move::NULL, 20, 6, Bound::Exact, false);
    assert!(t.probe(newcomer).is_some(), "the new result was not stored");
    assert!(t.probe(keys[1]).is_none(), "the depth-3 slot survived");
    for i in [0usize, 2, 3] {
        assert!(
            t.probe(keys[i]).is_some(),
            "the depth-{} slot was taken instead",
            depths[i]
        );
    }
}

#[test]
fn a_deeper_result_for_the_same_position_is_kept() {
    let t = one_bucket();
    t.new_search();
    let key = 0x0BAD_C0DE_0BAD_C0DE;
    t.store(key, Move::NULL, 100, 8, Bound::Exact, false);
    // A shallower bound tells the next probe less than what is there.
    t.store(key, Move::NULL, 200, 3, Bound::Lower, false);
    assert_eq!(t.probe(key).expect("still there").depth, 8);
    assert_eq!(t.probe(key).expect("still there").score, 100);
    // A shallower *exact* score is worth having: it is a value, not a bound.
    t.store(key, Move::NULL, 300, 3, Bound::Exact, false);
    assert_eq!(t.probe(key).expect("still there").depth, 3);
    assert_eq!(t.probe(key).expect("still there").score, 300);
    // And a deeper result always replaces.
    t.store(key, Move::NULL, 400, 12, Bound::Upper, false);
    assert_eq!(t.probe(key).expect("still there").depth, 12);
    // One position occupies one slot however many times it is stored.
    let other = 0x1111_2222_3333_4444;
    t.store(other, Move::NULL, 1, 1, Bound::Exact, false);
    assert!(t.probe(other).is_some());
    assert!(t.probe(key).is_some());
}

/// A flag that bought a store two plies here would move the bench, so that belongs with a reader. A
/// full bucket gives up its shallowest slot whatever the flags say.
#[test]
fn the_flag_changes_nothing_that_is_replaced() {
    let t = one_bucket();
    t.new_search();
    let key = 0x0BAD_C0DE_0BAD_C0DE;
    t.store(key, Move::NULL, 100, 8, Bound::Lower, false);
    for depth in [7u8, 6, 5, 4] {
        t.store(key, Move::NULL, 200, depth, Bound::Lower, true);
        let hit = t.probe(key).expect("still there");
        assert_eq!(
            (hit.depth, hit.score, hit.pv),
            (8, 100, false),
            "a flagged depth {depth}"
        );
    }
    let keys: Vec<u64> = (1..=3).map(|i| i * 0x0123_4567_89AB_CDEF).collect();
    for (&other, depth) in keys.iter().zip([9u8, 3, 7]) {
        t.store(other, Move::NULL, 10, depth, Bound::Exact, depth == 3);
    }
    t.store(
        0xFEED_FACE_CAFE_BEEF,
        Move::NULL,
        20,
        6,
        Bound::Exact,
        false,
    );
    assert!(
        t.probe(keys[1]).is_none(),
        "the flagged depth-3 slot survived"
    );
}

/// A shallow store displaces a deep one once, then takes back its own slot, so a deep bucket keeps
/// three. Refusing low-value stores was rejected: leaves are almost all of the tree, so almost
/// every store would be refused.
#[test]
fn a_shallow_result_takes_one_slot_of_a_deep_bucket_and_no_more() {
    let t = one_bucket();
    t.new_search();
    let keys: Vec<u64> = (1..=4).map(|i| i * 0x0123_4567_89AB_CDEF).collect();
    for &key in &keys {
        t.store(key, Move::NULL, 10, 20, Bound::Exact, false);
    }
    let mut shallow = Vec::new();
    for i in 0..4u64 {
        let key = 0xAAAA_BBBB_CCCC_DDDD ^ (i * 0x1_0000_0000);
        t.store(key, Move::NULL, 10, 1, Bound::Exact, false);
        shallow.push(key);
        let deep = keys.iter().filter(|&&k| t.probe(k).is_some()).count();
        assert_eq!(
            deep,
            3,
            "after {} shallow stores the bucket holds {deep} deep results, not 3",
            i + 1
        );
    }
    // Only the last shallow result is still there: each took the previous
    // one's slot.
    let kept = shallow.iter().filter(|&&k| t.probe(k).is_some()).count();
    assert_eq!(kept, 1, "{kept} of the four shallow results survived");
    assert!(
        t.probe(shallow[3]).is_some(),
        "the newest one is the one kept"
    );
}

/// Without aging a bucket of deep results holds its slots all game; a generation is worth eight
/// ply.
#[test]
fn a_new_search_ages_what_is_already_there() {
    let deep_survivors = |generations: usize| -> usize {
        let t = one_bucket();
        t.new_search();
        let keys: Vec<u64> = (1..=4).map(|i| i * 0x0123_4567_89AB_CDEF).collect();
        for &key in &keys {
            t.store(key, Move::NULL, 10, 20, Bound::Exact, false);
        }
        for _ in 0..generations {
            t.new_search();
        }
        for i in 0..4u64 {
            t.store(
                0xAAAA_BBBB_CCCC_DDDD ^ (i * 0x1_0000_0000),
                Move::NULL,
                10,
                1,
                Bound::Exact,
                false,
            );
        }
        keys.iter().filter(|&&k| t.probe(k).is_some()).count()
    };
    // In the same search, four shallow stores share one slot (above).
    assert_eq!(deep_survivors(0), 3);
    // Three generations on, twenty ply less twenty-four is worth less than
    // one, and the same four stores take the bucket over.
    assert_eq!(
        deep_survivors(3),
        0,
        "aging never freed the bucket: a table that fills once stays filled"
    );
    let t = one_bucket();
    for i in 1..=5 {
        t.new_search();
        assert_eq!(t.generation(), i);
    }
}

#[test]
fn clearing_empties_the_table_and_resets_the_generation() {
    let t = table(1);
    for _ in 0..5 {
        t.new_search();
    }
    let keys: Vec<u64> = (1..=200u64)
        .map(|i| i.wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .collect();
    for &key in &keys {
        t.store(key, Move::NULL, 7, 3, Bound::Exact, false);
    }
    let before = keys.iter().filter(|&&k| t.probe(k).is_some()).count();
    assert!(before > 150, "only {before} of 200 results were stored");
    t.clear();
    assert_eq!(t.generation(), 0, "the generation survived a clear");
    for &key in &keys {
        assert!(t.probe(key).is_none(), "a result survived a clear");
    }
}

/// Sixteen mebibytes is four shares, so the counts below ask for one thread, fewer threads than
/// shares, as many and more; the one-mebibyte table is too small to share at all.
#[test]
fn a_clear_by_several_threads_leaves_what_a_clear_by_one_does() {
    let keys: Vec<u64> = (1..=4_000u64)
        .map(|i| i.wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .collect();
    for mb in [1, 16] {
        let t = table(mb);
        for threads in [0, 1, 2, 3, 4, 7, 64] {
            t.new_search();
            for &key in &keys {
                t.store(key, Move::NULL, 7, 3, Bound::Exact, false);
            }
            let before = keys.iter().filter(|&&k| t.probe(k).is_some()).count();
            assert!(before > 3_000, "only {before} of 4,000 results were stored");
            t.clear_with(threads);
            assert_eq!(t.generation(), 0, "{mb} MB, {threads} threads");
            let left = keys.iter().filter(|&&k| t.probe(k).is_some()).count();
            assert_eq!(left, 0, "{mb} MB, {threads} threads");
        }
    }
}

// ---------------------------------------------------------------------------
// What the table does to a search
// ---------------------------------------------------------------------------

/// The baseline, a table of no buckets, reproduces the tableless engine's count exactly. A hit
/// reorders what index-keyed reductions and pruning read, so per position saving is the rule and
/// not an invariant; the aggregate carries the force.
#[test]
fn the_table_saves_nodes() {
    let mut cheaper = 0;
    let fens = gate_fens();
    let (mut total_with, mut total_without) = (0u64, 0u64);
    for fen in &fens {
        let without = nodes_without_iir(&mut support::position(fen), GATE_DEPTH, &no_table());
        let with = nodes_without_iir(
            &mut support::position(fen),
            GATE_DEPTH,
            &table(tt::DEFAULT_HASH_MB),
        );
        total_with += with;
        total_without += without;
        if with < without {
            cheaper += 1;
        }
    }
    println!(
        "depth {GATE_DEPTH}, {} positions: {total_without} nodes without the table, \
         {total_with} with, cheaper in {cheaper}",
        fens.len()
    );
    assert!(
        cheaper >= fens.len() - 6,
        "the table saved nothing in {} of {} positions",
        fens.len() - cheaper,
        fens.len()
    );
    assert!(
        total_with * 2 < total_without,
        "{total_with} against {total_without} is not a saving worth a table"
    );
}

/// A child is stored at exactly D-1, or D where its move gave check, so this also pins the
/// extension at one ply on checking moves only; nothing may claim more than D. Coverage is over the
/// set, because a root child returning from the margins keeps a shallower iteration's entry, which
/// is no overstatement.
#[test]
fn no_entry_claims_more_depth_than_was_searched() {
    let depth = 6u32;
    let (mut total_at_full_depth, mut total_children) = (0usize, 0usize);
    for fen in [
        support::standard_fen("startpos"),
        support::standard_fen("pos3"),
        support::ENDGAME_FENS[3].to_string(),
    ] {
        let tt = table(tt::DEFAULT_HASH_MB);
        let mut b = support::position(&fen);
        let _ = search_with(&mut b, depth, &tt);
        let mut at_full_depth = 0;
        let mut children = 0;
        for m in generate_legal(&b).iter() {
            b.make_move(m);
            // What this child was entitled to: one ply back if the move
            // gave check, and nothing otherwise.
            let gave_check = b.in_check();
            let entitled = if gave_check { depth } else { depth - 1 };
            if let Some(hit) = tt.probe(b.key()) {
                assert!(
                    u32::from(hit.depth) <= entitled,
                    "{fen}: a child of the root claims depth {} after a depth-{depth} \
                     search, and its move gave {}",
                    hit.depth,
                    if gave_check { "check" } else { "no check" }
                );
                if u32::from(hit.depth) == entitled {
                    at_full_depth += 1;
                }
                children += 1;
            }
            b.unmake_move(m);
        }
        total_at_full_depth += at_full_depth;
        total_children += children;
    }
    assert!(
        total_at_full_depth * 2 >= total_children && total_at_full_depth > 0,
        "only {total_at_full_depth} of {total_children} stored children were searched \
         to the depth their move entitled them to, so the claim above is not being \
         checked against anything"
    );
}

/// The second search must be cheaper, or the table was cold and nothing observed proved anything.
/// Same-move stability across repeats is not asserted, since index-keyed pruning can change the
/// move a repeat finds.
#[test]
fn a_repeated_search_reuses_a_warm_table() {
    let fens = gate_fens();
    let mut warmed = 0;
    for fen in &fens {
        let tt = table(tt::DEFAULT_HASH_MB);
        let (_, _, first_nodes) = search_with(&mut support::position(fen), GATE_DEPTH, &tt);
        let mut cheapest = first_nodes;
        for _ in 1..6 {
            let (_, _, nodes) = search_with(&mut support::position(fen), GATE_DEPTH, &tt);
            cheapest = cheapest.min(nodes);
        }
        if cheapest < first_nodes {
            warmed += 1;
        }
    }
    assert_eq!(
        warmed,
        fens.len(),
        "the table was cold in {} of {} positions, so this gate proved nothing there",
        fens.len() - warmed,
        fens.len()
    );
}

/// A mate stored at the root's scale presents as mate in four announced twice in a row.
#[test]
fn mate_distances_survive_a_warm_table() {
    // Mate in two, three plies, found at depth four (the mated side is
    // found to have no moves only at a node that generates them).
    let positions = [
        ("8/7k/R7/8/8/8/8/1R4K1 w - - 0 1", mate_in(3)),
        ("7k/8/5K2/8/8/8/8/Q7 w - - 0 1", mate_in(3)),
        ("4r1k1/5ppp/8/3Q4/2B5/8/8/6K1 w - - 0 1", mate_in(3)),
        // Mate in one, and being mated in one.
        ("7k/8/6K1/8/8/8/8/1R6 w - - 0 1", mate_in(1)),
    ];
    for (fen, expected) in positions {
        let tt = table(tt::DEFAULT_HASH_MB);
        for repeat in 0..4 {
            let (_, score, _) = search_with(&mut support::position(fen), 4, &tt);
            assert_eq!(score, expected, "{fen}: search {repeat} scored {score}");
        }
        // The same table, now at other depths: an entry written at one
        // depth is read at another, which is where an unadjusted mate
        // score surfaces.
        for depth in [2, 3, 4, 5, 6] {
            let (_, score, _) = search_with(&mut support::position(fen), depth, &tt);
            if depth >= 4 {
                assert_eq!(score, expected, "{fen} at depth {depth}: scored {score}");
            }
        }
    }

    // Being mated keeps its distance too, at every depth past the mate.
    let fen = "7k/8/6K1/8/8/8/8/1R6 b - - 0 1";
    let tt = table(tt::DEFAULT_HASH_MB);
    for depth in [3, 4, 5, 6, 5, 4, 3] {
        let (_, score, _) = search_with(&mut support::position(fen), depth, &tt);
        assert_eq!(score, mated_in(2), "depth {depth}: scored {score}");
    }
}

/// Interactive rather than piped: `quit` stops a running search, so a piped session prints no
/// `info` line to read.
fn three_searches(setup: &str, between: &[&str]) -> Vec<u64> {
    let go = format!("go depth {GATE_DEPTH}");
    let mut engine = support::Engine::spawn();
    engine.sync();
    let mut counts = Vec::new();
    for round in 0..3 {
        if round == 2 {
            for line in between {
                engine.send(line);
            }
        }
        engine.send(setup);
        engine.send(&go);
        let lines = engine.read_until("bestmove ");
        let info = lines
            .iter()
            .rfind(|l| l.starts_with(&format!("info depth {GATE_DEPTH} ")))
            .unwrap_or_else(|| panic!("no completed iteration in {lines:?}"));
        let toks: Vec<&str> = info.split_whitespace().collect();
        let at = toks.iter().position(|t| *t == "nodes").expect("nodes");
        counts.push(toks[at + 1].parse().expect("a node count"));
    }
    engine.quit();
    counts
}

/// Through the binary, where a GUI sends the command.
#[test]
fn ucinewgame_makes_the_next_search_cold() {
    let setup = format!("position fen {}", support::standard_fen("startpos"));
    let counts = three_searches(&setup, &["ucinewgame"]);
    assert!(
        counts[1] < counts[0],
        "the second search was not cheaper, so the table is not being kept: {counts:?}"
    );
    assert_eq!(
        counts[2], counts[0],
        "the search after ucinewgame did not start cold: {counts:?}"
    );
}

/// Even at the size already in use: a new size is a new table, not a resized one.
#[test]
fn setting_hash_makes_the_next_search_cold() {
    let setup = format!("position fen {}", support::standard_fen("startpos"));
    let same = format!("setoption name Hash value {}", tt::DEFAULT_HASH_MB);
    let counts = three_searches(&setup, &[&same]);
    assert!(counts[1] < counts[0], "{counts:?}");
    assert_eq!(
        counts[2], counts[0],
        "the search after setting Hash did not start cold: {counts:?}"
    );
}

// ---------------------------------------------------------------------------
// The bench seam
// ---------------------------------------------------------------------------

/// Not `bench::DEPTH`, which moves: a 16 MB table holds the whole run to depth eleven and saturates
/// above it, so nine sits three plies clear.
const SEAM_DEPTH: u32 = 9;

/// Each position's count must equal its standalone cost; the second half shows an uncleared run
/// really moves, so the first is testing something.
#[test]
fn the_bench_clears_the_table_between_positions() {
    let report = bench::bench();
    let fens = bench::positions();
    assert_eq!(report.lines.len(), fens.len());
    for line in &report.lines {
        let (best, _, nodes) = search_with(
            &mut bench_position(&line.fen),
            bench::DEPTH,
            &table(bench::HASH_MB),
        );
        assert_eq!(
            nodes, line.nodes,
            "{}: the bench counted {} nodes, a standalone search {nodes}",
            line.fen, line.nodes
        );
        assert_eq!(best, line.best, "{}", line.fen);
    }

    // A factor rather than a direction: a table that no longer holds the run makes the second pass
    // wobble either way.
    let shared = table(bench::HASH_MB);
    let pass = |shared: &Table| -> u64 {
        fens.iter()
            .map(|fen| search_with(&mut support::position(fen), SEAM_DEPTH, shared).2)
            .sum()
    };
    let first = pass(&shared);
    let second = pass(&shared);
    assert!(
        second * 4 < first,
        "a second pass over the same table cost {second} against {first}, inside the \
         factor of four this gate needs to be discriminating at all"
    );
}

/// Compiled in, not passed, and the summary line says what it was.
#[test]
fn the_bench_records_the_table_size_it_ran_at() {
    const { assert!(bench::HASH_MB >= 1) };
    let out = std::process::Command::new(support::binary())
        .arg("bench")
        .output()
        .expect("run cadence bench");
    let out = String::from_utf8(out.stdout).expect("stdout is UTF-8");
    assert!(
        out.contains(&format!("hash {} MB", bench::HASH_MB)),
        "the summary does not name the table size: {out}"
    );
}

/// A cutoff written early in a fifty-move window is not trusted late in it, since the key does not
/// carry the clock: at a halfmove clock of 98 a warm table scores what an empty one does.
#[test]
fn a_table_cutoff_is_refused_late_in_the_fifty_move_window() {
    let early = "7k/8/8/8/8/8/8/KQ6 w - - 0 1";
    let late = "7k/8/8/8/8/8/8/KQ6 w - - 98 1";
    let warm = table(tt::DEFAULT_HASH_MB);
    let _ = search_with(&mut support::position(early), 2, &warm);
    let (_, on_warm, _) = search_with(&mut support::position(late), 2, &warm);
    let empty = table(tt::DEFAULT_HASH_MB);
    let (_, on_empty, _) = search_with(&mut support::position(late), 2, &empty);
    assert_eq!(
        on_warm, on_empty,
        "at a clock of 98 the warm table scored {on_warm} and an empty one {on_empty}"
    );
}

/// The other way round: a score the fifty-move draw cut short late in a window is not reused early
/// in one, so at a clock of 0 a table warmed at a clock of 98 scores what an empty one does.
#[test]
fn a_score_cut_short_by_the_fifty_move_rule_is_not_reused_early_in_the_window() {
    let early = "7k/8/8/8/8/8/8/KQ6 w - - 0 1";
    let late = "7k/8/8/8/8/8/8/KQ6 w - - 98 1";
    let warm = table(tt::DEFAULT_HASH_MB);
    let _ = search_with(&mut support::position(late), 2, &warm);
    let (_, on_warm, _) = search_with(&mut support::position(early), 2, &warm);
    let empty = table(tt::DEFAULT_HASH_MB);
    let (_, on_empty, _) = search_with(&mut support::position(early), 2, &empty);
    assert_eq!(
        on_warm, on_empty,
        "at a clock of 0 the table warmed at 98 scored {on_warm} and an empty one {on_empty}"
    );
}

/// A game's moves to White's 50th, where Qf3+ allows ...Ke7, the third time that position stands.
/// The 94th ply is White's 48th move, the same position with that one only once behind it.
const REPEATED_GAME: &str = concat!(
    "d2d4 g8f6 g1f3 e7e6 g2g3 b7b5 f1g2 d7d5 c1g5 b8d7 f3e5 d7e5 ",
    "d4e5 h7h6 g5f6 g7f6 e5f6 d8f6 c2c3 h6h5 h2h4 b5b4 e1g1 h8g8 ",
    "b1d2 c7c6 a1c1 c8d7 e2e4 b4c3 c1c3 a8b8 d1c1 f8b4 c3b3 g8g4 ",
    "f1e1 b8b5 e1e3 f6d8 d2f1 d5d4 e3f3 d8b8 f1d2 b8c7 d2c4 b4f8 ",
    "e4e5 b5c5 g2h3 g4g7 h3f1 d7c8 c1f4 g7g4 f4f6 c5c4 b3b8 g4g7 ",
    "b8c8 c7c8 f1c4 a7a5 f6f4 c8d7 f3b3 d7a7 f4f3 a7c7 c4a6 c7e5 ",
    "f3c6 e8e7 a6b5 e5d6 c6e8 e7f6 b3f3 f6e5 f3f7 g7f7 e8f7 d6e7 ",
    "f7h5 e5d6 h5f3 e7d8 f3f4 e6e5 f4f3 d6e7 f3b7 e7f6 b7f3 f6e7 ",
    "f3b7 e7f6",
);

/// The score `go` ends on, in centipawns.
fn last_score(lines: &[String]) -> i32 {
    let line = lines
        .iter()
        .rev()
        .find(|l| l.contains(" score cp "))
        .unwrap_or_else(|| panic!("no centipawn score in {lines:?}"));
    let after = line.split(" score cp ").nth(1).expect("a score");
    after
        .split_whitespace()
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("{line}"))
}

/// Qf3+ searched at White's 48th move leaves an exact score for the position after it. At the
/// 50th one reply completes a threefold, so the position is worth the draw whatever was stored.
#[test]
fn a_stored_score_is_not_reused_past_a_threefold_the_game_has_since_reached() {
    let plies: Vec<&str> = REPEATED_GAME.split_whitespace().collect();
    assert_eq!(plies.len(), 98);
    let mut e = support::Engine::spawn();
    e.send("uci");
    e.read_until("uciok");
    e.send(&format!(
        "position startpos moves {}",
        plies[..94].join(" ")
    ));
    e.send("go depth 4 searchmoves b7f3");
    let early = last_score(&e.read_until("bestmove "));
    e.send(&format!("position startpos moves {}", plies.join(" ")));
    e.send("go depth 4 searchmoves b7f3");
    let late = last_score(&e.read_until("bestmove "));
    e.quit();
    assert!(
        early > 300,
        "at the 48th move Qf3+ scored {early}, not a win"
    );
    assert_eq!(
        late, 0,
        "at the 50th move Qf3+ scored {late}, past the threefold it allows"
    );
}

/// Below a clock of 90 a result can still reach past the fifty-move draw. At a clock of 89 an exact
/// draw planted at every child of the root is refused at depth 11 and taken at depth 10.
#[test]
fn a_deep_result_is_refused_where_its_depth_reaches_the_fifty_move_draw() {
    let late = "7k/8/8/8/8/8/8/KQ6 w - - 88 1";
    let planted = |depth: Option<u8>| {
        let t = table(tt::DEFAULT_HASH_MB);
        let mut b = support::position(late);
        if let Some(depth) = depth {
            for m in generate_legal(&b).iter() {
                b.make_move(m);
                t.store(b.key(), Move::NULL, 0, depth, Bound::Exact, false);
                b.unmake_move(m);
            }
        }
        search_with(&mut b, 2, &t).1
    };
    let empty = planted(None);
    assert_eq!(
        planted(Some(11)),
        empty,
        "a depth-11 result at a clock of 89 reaches the draw and was taken"
    );
    assert_ne!(
        planted(Some(10)),
        empty,
        "a depth-10 result at a clock of 89 stops short of the draw and was not taken"
    );
}

/// A depth-0 store keeps only a move, so it gives way to a deeper result for the same position,
/// even when its bound is exact.
#[test]
fn a_depth_zero_store_keeps_a_deeper_result_for_the_same_position() {
    let t = one_bucket();
    t.new_search();
    let key = 0x0BAD_C0DE_0BAD_C0DE;
    t.store(key, Move::NULL, 100, 8, Bound::Exact, false);
    t.store(key, Move::NULL, 300, 0, Bound::Exact, false);
    let hit = t.probe(key).expect("still there");
    assert_eq!(
        (hit.depth, hit.score),
        (8, 100),
        "the depth-0 store replaced depth 8"
    );
}

/// Nor does a depth-0 store take a slot from a bucket of current deep results.
#[test]
fn a_depth_zero_store_takes_no_slot_from_a_deep_bucket() {
    let t = one_bucket();
    t.new_search();
    let keys: Vec<u64> = (1..=4).map(|i| i * 0x0123_4567_89AB_CDEF).collect();
    for &key in &keys {
        t.store(key, Move::NULL, 10, 20, Bound::Exact, false);
    }
    t.store(
        0xAAAA_BBBB_CCCC_DDDD,
        Move::NULL,
        10,
        0,
        Bound::Exact,
        false,
    );
    let deep = keys.iter().filter(|&&k| t.probe(k).is_some()).count();
    assert_eq!(deep, 4, "a depth-0 store left {deep} of 4 deep results");
}

// ---------------------------------------------------------------------------
// The prefetch before a probe
// ---------------------------------------------------------------------------

/// A table seeded with random entries answers every probe alike after `touch` and without it, for
/// keys stored and keys not, so the prefetch the search issues changes no answer.
#[test]
fn a_probe_after_a_touch_answers_as_one_without() {
    let tt = table(1);
    let mut rng = Rng::new(0x5eed_cafe);
    let legal = generate_legal(&Board::from_fen(cadence_core::START_FEN).expect("the start"));
    let mut keys = Vec::new();
    for _ in 0..20_000 {
        let key = rng.next_u64();
        let mv = legal.as_slice()[rng.below(legal.len())];
        let bound = [Bound::Lower, Bound::Upper, Bound::Exact][rng.below(3)];
        let score = i16::try_from(rng.below(2001)).expect("a score") - 1000;
        let depth = u8::try_from(rng.below(30)).expect("a depth");
        tt.store(key, mv, score, depth, bound, rng.below(2) == 0);
        keys.push(key);
    }
    keys.extend((0..20_000).map(|_| rng.next_u64()));
    let mut hits = 0;
    for &key in &keys {
        let plain = tt.probe(key);
        tt.touch(key);
        assert_eq!(tt.probe(key), plain, "key {key:#x}");
        hits += usize::from(plain.is_some());
    }
    assert!(hits > 1_000, "only {hits} of the probes found an entry");
}
