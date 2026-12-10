// SPDX-License-Identifier: GPL-3.0-or-later

//! Replacement and aging.

use cadence_core::Move;
use cadence_engine::tt::{Bound, Table};

use super::{one_bucket, table};
use crate::support::Rng;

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

/// An entry the search has just read is in use, so a full bucket gives up an entry nobody has read
/// since an earlier search instead.
#[test]
fn a_probe_keeps_an_old_entry_from_being_the_first_given_up() {
    let t = one_bucket();
    t.new_search();
    let keys: Vec<u64> = (1..=5).map(|i| i * 0x0123_4567_89AB_CDEF).collect();
    for &key in &keys[..4] {
        t.store(key, Move::NULL, 10, 6, Bound::Exact, false);
    }
    t.new_search();
    assert!(t.probe(keys[0]).is_some(), "the first was not stored");
    t.store(keys[4], Move::NULL, 20, 6, Bound::Exact, false);
    assert!(t.probe(keys[4]).is_some(), "the newcomer was not stored");
    assert!(
        t.probe(keys[0]).is_some(),
        "the entry read in this search was given up"
    );
    let gone = keys[1..4]
        .iter()
        .filter(|&&k| t.probe(k).is_none())
        .count();
    assert_eq!(
        gone, 1,
        "one entry unread since the last search goes, {gone} went"
    );
}

/// A probe that moves an entry to the current search changes nothing else it holds, so each later
/// search reads what was stored.
#[test]
fn an_entry_read_in_later_searches_reads_as_it_was_stored() {
    let t = one_bucket();
    t.new_search();
    let key = 0x0123_4567_89AB_CDEF;
    t.store_with_eval(
        key,
        Move::from_bits(0x0F3C),
        -37,
        9,
        Bound::Lower,
        true,
        Some(55),
    );
    let stored = t.probe(key).expect("the entry was stored");
    for search in 1..=3 {
        t.new_search();
        assert_eq!(t.probe(key), Some(stored), "search {search}");
    }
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
