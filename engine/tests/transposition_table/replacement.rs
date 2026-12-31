// SPDX-License-Identifier: GPL-3.0-or-later

//! Which entry a full bucket gives up, and how old entries come to count for less.

use cadence_core::Move;
use cadence_engine::transposition_table::{Bound, Table};

use super::{one_bucket, table};
use crate::support::Rng;

/// A table that returned whatever its bucket held would still give the same answer every time, so a
/// test of repeated searches would not notice.
#[test]
fn a_probe_returns_only_what_was_stored_for_that_key() {
    // Few buckets and many keys, so that a probe which did not compare the key would nearly always
    // find something.
    let t = Table::with_buckets(64).expect("a 64-bucket table");
    t.new_search();
    let mut rng = Rng::new(0xC0FF_EE00);
    let keys: Vec<u64> = (0..2000).map(|_| rng.next_u64()).collect();
    // The depth depends on the key, so a result found under the wrong key gives itself away.
    let depth_of = |key: u64| -> u8 { (key % 200) as u8 + 1 };
    for &key in &keys {
        t.store(key, Move::NULL, 0, depth_of(key), Bound::Exact);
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
        t.store(key, Move::NULL, 10, 4 + i as u8, Bound::Exact);
    }
    for (i, &key) in keys.iter().enumerate() {
        let hit = t
            .probe(key)
            .unwrap_or_else(|| panic!("key {i} was evicted from a bucket with room"));
        assert_eq!(hit.depth, 4 + i as u8);
    }
}

/// The deepest results cost the most to find.
#[test]
fn the_shallowest_slot_is_the_one_replaced() {
    let t = one_bucket();
    t.new_search();
    let keys: Vec<u64> = (1..=4).map(|i| i * 0x0123_4567_89AB_CDEF).collect();
    let depths = [9u8, 3, 7, 5];
    for (&key, &depth) in keys.iter().zip(&depths) {
        t.store(key, Move::NULL, 10, depth, Bound::Exact);
    }
    let newcomer = 0xFEED_FACE_CAFE_BEEF;
    t.store(newcomer, Move::NULL, 20, 6, Bound::Exact);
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
    t.store(key, Move::NULL, 100, 8, Bound::Exact);
    // A shallow bound tells the next probe less than the deeper result it would replace.
    t.store(key, Move::NULL, 200, 3, Bound::Lower);
    assert_eq!(t.probe(key).expect("still there").depth, 8);
    assert_eq!(t.probe(key).expect("still there").score.to_bits(), 100);
    // A shallow exact score does replace it, because it is a value and not only a bound.
    t.store(key, Move::NULL, 300, 3, Bound::Exact);
    assert_eq!(t.probe(key).expect("still there").depth, 3);
    assert_eq!(t.probe(key).expect("still there").score.to_bits(), 300);
    t.store(key, Move::NULL, 400, 12, Bound::Upper);
    assert_eq!(t.probe(key).expect("still there").depth, 12);
    // One position takes one slot, however many times it is stored.
    let other = 0x1111_2222_3333_4444;
    t.store(other, Move::NULL, 1, 1, Bound::Exact);
    assert!(t.probe(other).is_some());
    assert!(t.probe(key).is_some());
}

/// A shallow result of depth 1 or more takes one slot from a bucket of deep results, and the next
/// one takes that same slot again. A result of depth 0 takes none.
#[test]
fn a_shallow_result_takes_one_slot_of_a_deep_bucket_and_no_more() {
    let t = one_bucket();
    t.new_search();
    let keys: Vec<u64> = (1..=4).map(|i| i * 0x0123_4567_89AB_CDEF).collect();
    for &key in &keys {
        t.store(key, Move::NULL, 10, 20, Bound::Exact);
    }
    let mut shallow = Vec::new();
    for i in 0..4u64 {
        let key = 0xAAAA_BBBB_CCCC_DDDD ^ (i * 0x1_0000_0000);
        t.store(key, Move::NULL, 10, 1, Bound::Exact);
        shallow.push(key);
        let deep = keys.iter().filter(|&&k| t.probe(k).is_some()).count();
        assert_eq!(
            deep,
            3,
            "after {} shallow stores the bucket holds {deep} deep results, not 3",
            i + 1
        );
    }
    let kept = shallow.iter().filter(|&&k| t.probe(k).is_some()).count();
    assert_eq!(kept, 1, "{kept} of the four shallow results survived");
    assert!(
        t.probe(shallow[3]).is_some(),
        "the newest one is the one kept"
    );
}

/// Without ageing, a bucket of deep results would keep its slots for the whole game. Each new
/// search takes eight plies off what an older entry is worth.
#[test]
fn a_new_search_ages_what_is_already_there() {
    let deep_survivors = |generations: usize| -> usize {
        let t = one_bucket();
        t.new_search();
        let keys: Vec<u64> = (1..=4).map(|i| i * 0x0123_4567_89AB_CDEF).collect();
        for &key in &keys {
            t.store(key, Move::NULL, 10, 20, Bound::Exact);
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
            );
        }
        keys.iter().filter(|&&k| t.probe(k).is_some()).count()
    };
    // Within one search the four shallow stores share a slot, as above.
    assert_eq!(deep_survivors(0), 3);
    // Three searches later a depth of 20 is worth 20 less 24, below a depth of 1, so the same four
    // stores take the whole bucket.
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
        t.store(key, Move::NULL, 7, 3, Bound::Exact);
    }
    let before = keys.iter().filter(|&&k| t.probe(k).is_some()).count();
    assert!(before > 150, "only {before} of 200 results were stored");
    t.clear();
    assert_eq!(t.generation(), 0, "the generation survived a clear");
    for &key in &keys {
        assert!(t.probe(key).is_none(), "a result survived a clear");
    }
}

/// A clear is shared between threads only in parts of at least four mebibytes. So 16 MB makes at
/// most four parts, asked for with fewer threads than that, as many and more, and 1 MB is too small
/// to share.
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
                t.store(key, Move::NULL, 7, 3, Bound::Exact);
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
