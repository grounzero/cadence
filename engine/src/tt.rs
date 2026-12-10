// SPDX-License-Identifier: GPL-3.0-or-later

//! Open-addressed 64-byte buckets of four slots, indexed by the Zobrist key.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use cadence_core::Move;

/// What the STC preset passes.
pub const DEFAULT_HASH_MB: usize = 16;

/// 16,384 buckets: small enough to be useless, large enough to work.
pub const MIN_HASH_MB: usize = 1;

/// Past any machine the engine is tested on; the allocation is fallible either way.
pub const MAX_HASH_MB: usize = 1 << 18;

/// The fewest buckets worth a thread of their own in [`Table::clear_with`], four mebibytes.
const CLEAR_CHUNK: usize = 1 << 16;

/// Four sixteen-byte slots fill one cache line, so a whole-bucket probe costs one miss.
const SLOTS: usize = 4;

/// Buckets [`Table::hashfull`] looks at. Four slots each, so the sample is the thousand a
/// permill is a count of.
const SAMPLE_BUCKETS: usize = 250;

/// Plies of depth one generation of age is worth when choosing a full bucket's victim.
const AGE_PENALTY: i32 = 8;

const AGE_MASK: u8 = 0x3F;

/// Fail-soft returns three kinds of value, and a table that does not distinguish them cannot be
/// probed safely.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Bound {
    /// At least the score.
    Lower = 1,
    /// At most the score.
    Upper = 2,
    /// The score is the value.
    Exact = 3,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Hit {
    /// Tried first whatever `depth` says: a hit too shallow to answer still names the move that
    /// answered before.
    pub mv: Move,
    /// Relative to the node it was stored at, not the root.
    pub score: i16,
    pub depth: u8,
    pub bound: Bound,
    /// The node that stored it had a full window, or inherited the flag.
    pub pv: bool,
    /// The node's static evaluation before any correction, where it read one in reach of the
    /// field. The key does not carry the fifty-move clock, so a scaling by it goes on after this.
    pub eval: Option<i16>,
}

/// The data word of a slot. The fifteen bits above the flag hold the static evaluation, zero for
/// none.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Entry(u64);

const MOVE_SHIFT: u32 = 0;
const SCORE_SHIFT: u32 = 16;
const DEPTH_SHIFT: u32 = 32;
const BOUND_SHIFT: u32 = 40;
const AGE_SHIFT: u32 = 42;
const PV_SHIFT: u32 = 48;
const EVAL_SHIFT: u32 = 49;
const EVAL_MASK: u64 = 0x7FFF;
/// Added to an evaluation as it is stored, so the field's zero is none.
const EVAL_OFFSET: i32 = 1 << 14;
/// The widest evaluation an entry holds; a wider one is stored as none and read from the board.
pub const MAX_STORED_EVAL: i32 = EVAL_OFFSET - 1;

/// The score of an entry that keeps only its move, below every score a search returns. No probe
/// cuts on it, whatever its depth or bound.
pub const MOVE_ONLY: i16 = -32_001;

impl Entry {
    /// No bound, so it decodes to nothing.
    pub const EMPTY: Entry = Entry(0);

    /// `age` is masked to six bits.
    #[must_use]
    pub const fn new(mv: Move, score: i16, depth: u8, bound: Bound, age: u8, pv: bool) -> Entry {
        Entry(
            ((mv.to_bits() as u64) << MOVE_SHIFT)
                | ((score as u16 as u64) << SCORE_SHIFT)
                | ((depth as u64) << DEPTH_SHIFT)
                | ((bound as u64) << BOUND_SHIFT)
                | (((age & AGE_MASK) as u64) << AGE_SHIFT)
                | ((pv as u64) << PV_SHIFT),
        )
    }

    /// The same entry holding `eval`, or holding none where `eval` is past `MAX_STORED_EVAL`.
    #[must_use]
    pub const fn with_eval(self, eval: i32) -> Entry {
        if eval < -MAX_STORED_EVAL || eval > MAX_STORED_EVAL {
            return self;
        }
        let field = (eval + EVAL_OFFSET) as u64;
        Entry((self.0 & !(EVAL_MASK << EVAL_SHIFT)) | (field << EVAL_SHIFT))
    }

    #[must_use]
    pub const fn to_bits(self) -> u64 {
        self.0
    }

    #[must_use]
    pub const fn from_bits(bits: u64) -> Entry {
        Entry(bits)
    }

    /// Zero for an untouched slot.
    #[must_use]
    const fn age(self) -> u8 {
        ((self.0 >> AGE_SHIFT) as u8) & AGE_MASK
    }

    /// The same entry at another age, masked to six bits, every other field kept.
    #[must_use]
    const fn with_age(self, age: u8) -> Entry {
        let mask = (AGE_MASK as u64) << AGE_SHIFT;
        Entry((self.0 & !mask) | (((age & AGE_MASK) as u64) << AGE_SHIFT))
    }

    /// The bound decides: zero is not a bound, so a never-written slot decodes to nothing whatever
    /// its other bits say.
    #[must_use]
    pub const fn decode(self) -> Option<Hit> {
        let bound = match (self.0 >> BOUND_SHIFT) & 0b11 {
            1 => Bound::Lower,
            2 => Bound::Upper,
            3 => Bound::Exact,
            _ => return None,
        };
        Some(Hit {
            mv: Move::from_bits((self.0 >> MOVE_SHIFT) as u16),
            score: ((self.0 >> SCORE_SHIFT) as u16).cast_signed(),
            depth: (self.0 >> DEPTH_SHIFT) as u8,
            bound,
            pv: (self.0 >> PV_SHIFT) & 1 == 1,
            eval: match ((self.0 >> EVAL_SHIFT) & EVAL_MASK) as i32 {
                0 => None,
                field => Some((field - EVAL_OFFSET) as i16),
            },
        })
    }
}

/// The lockless read: `Some` only when `word0 ^ word1` is `key` and the data decodes.
#[must_use]
pub fn verify(word0: u64, word1: u64, key: u64) -> Option<Hit> {
    if word0 ^ word1 != key {
        return None;
    }
    Entry::from_bits(word1).decode()
}

/// One slot: `key ^ data`, then `data`.
struct Slot {
    xor_key: AtomicU64,
    data: AtomicU64,
}

impl Slot {
    fn empty() -> Slot {
        Slot {
            xor_key: AtomicU64::new(0),
            data: AtomicU64::new(0),
        }
    }

    #[inline]
    fn read(&self) -> (u64, u64) {
        (
            self.xor_key.load(Ordering::Relaxed),
            self.data.load(Ordering::Relaxed),
        )
    }

    /// Under `Relaxed` nothing owes a reader this order; it only avoids widening the window in
    /// which a new key sits beside old data.
    #[inline]
    fn write(&self, key: u64, entry: Entry) {
        let data = entry.to_bits();
        self.data.store(data, Ordering::Relaxed);
        self.xor_key.store(key ^ data, Ordering::Relaxed);
    }
}

#[repr(align(64))]
struct Bucket {
    slots: [Slot; SLOTS],
}

impl Bucket {
    fn empty() -> Bucket {
        Bucket {
            slots: std::array::from_fn(|_| Slot::empty()),
        }
    }
}

const _: () = assert!(size_of::<Slot>() == 16);
const _: () = assert!(size_of::<Bucket>() == 64);
const _: () = assert!(align_of::<Bucket>() == 64);

/// Never resized: a new size is a new table.
pub struct Table {
    buckets: Box<[Bucket]>,
    generation: AtomicU8,
}

impl Table {
    /// Rounded down to whole buckets; `None` if allocation fails, because an engine that aborts on
    /// a GUI's oversized request loses the game.
    #[must_use]
    pub fn new(mb: usize) -> Option<Table> {
        let bytes = mb.checked_mul(1 << 20)?;
        Table::with_buckets(bytes / size_of::<Bucket>())
    }

    /// What a request for `asked` mebibytes is held to.
    #[must_use]
    pub fn clamped_mb(asked: usize) -> usize {
        asked.clamp(MIN_HASH_MB, MAX_HASH_MB)
    }

    /// Zero buckets never stores and never hits: the search with no table.
    #[must_use]
    pub fn with_buckets(buckets: usize) -> Option<Table> {
        let mut v: Vec<Bucket> = Vec::new();
        v.try_reserve_exact(buckets).ok()?;
        v.resize_with(buckets, Bucket::empty);
        Some(Table {
            buckets: v.into_boxed_slice(),
            generation: AtomicU8::new(0),
        })
    }

    #[must_use]
    pub fn buckets(&self) -> usize {
        self.buckets.len()
    }

    #[must_use]
    pub fn bytes(&self) -> usize {
        self.buckets.len() * size_of::<Bucket>()
    }

    /// Permill of the slots in the first `SAMPLE_BUCKETS` buckets. Counts a slot ever written, not
    /// one this search wrote, so within a game it only rises until [`Table::clear`].
    #[must_use]
    pub fn hashfull(&self) -> u32 {
        let sampled = SAMPLE_BUCKETS.min(self.buckets.len());
        if sampled == 0 {
            return 0;
        }
        let mut used = 0;
        for bucket in &self.buckets[..sampled] {
            for slot in &bucket.slots {
                // The data word alone: whether a slot was ever written needs no key.
                let (_, data) = slot.read();
                used += usize::from(Entry::from_bits(data).decode().is_some());
            }
        }
        (used * 1000 / (sampled * SLOTS)) as u32
    }

    /// `bench` calls this between positions, which makes its node count independent of position
    /// order.
    pub fn clear(&self) {
        self.clear_with(1);
    }

    /// The same table as [`Table::clear`] leaves, emptied by up to `threads` threads at once. A
    /// thread that cannot be started leaves its share to the caller, so the clear never fails.
    pub fn clear_with(&self, threads: usize) {
        let shares = threads.min(self.buckets.len() / CLEAR_CHUNK).max(1);
        if shares == 1 {
            empty(&self.buckets);
        } else {
            let each = self.buckets.len().div_ceil(shares);
            std::thread::scope(|scope| {
                let mut chunks = self.buckets.chunks(each);
                let own = chunks.next();
                for chunk in chunks {
                    let spawned =
                        std::thread::Builder::new().spawn_scoped(scope, move || empty(chunk));
                    if spawned.is_err() {
                        empty(chunk);
                    }
                }
                empty(own.unwrap_or_default());
            });
        }
        self.generation.store(0, Ordering::Relaxed);
    }

    /// Everything stored from now on is one generation younger.
    pub fn new_search(&self) {
        let next = self.generation.load(Ordering::Relaxed).wrapping_add(1) & AGE_MASK;
        self.generation.store(next, Ordering::Relaxed);
    }

    #[must_use]
    pub fn generation(&self) -> u8 {
        self.generation.load(Ordering::Relaxed)
    }

    /// A hit on an entry from an earlier search moves it to this one, so a full bucket gives up an
    /// entry nobody has read first. Only the age is rewritten, through a store's two-word write.
    #[must_use]
    pub fn probe(&self, key: u64) -> Option<Hit> {
        let bucket = self.bucket(key)?;
        for slot in &bucket.slots {
            let (word0, word1) = slot.read();
            if let Some(hit) = verify(word0, word1, key) {
                let entry = Entry::from_bits(word1);
                let generation = self.generation();
                if entry.age() != generation {
                    slot.write(key, entry.with_age(generation));
                }
                return Some(hit);
            }
        }
        None
    }

    /// `pv` is stored and never read here: what a full bucket gives up does not depend on it.
    pub fn store(&self, key: u64, mv: Move, score: i16, depth: u8, bound: Bound, pv: bool) {
        self.store_with_eval(key, mv, score, depth, bound, pv, None);
    }

    /// `store`, with the node's static evaluation where it read one.
    #[allow(
        clippy::too_many_arguments,
        reason = "the entry's fields, each its own type, as `store` takes them"
    )]
    pub fn store_with_eval(
        &self,
        key: u64,
        mv: Move,
        score: i16,
        depth: u8,
        bound: Bound,
        pv: bool,
        eval: Option<i32>,
    ) {
        let Some(bucket) = self.bucket(key) else {
            return;
        };
        let generation = self.generation();
        let mut fresh = Entry::new(mv, score, depth, bound, generation, pv);
        if let Some(eval) = eval {
            fresh = fresh.with_eval(eval);
        }
        let mut victim = 0;
        let mut worst = i32::MAX;
        for (i, slot) in bucket.slots.iter().enumerate() {
            let (word0, word1) = slot.read();
            let entry = Entry::from_bits(word1);
            let Some(hit) = entry.decode() else {
                slot.write(key, fresh);
                return;
            };
            if word0 ^ word1 == key {
                // A deeper result is kept against a shallower bound, which tells the next probe
                // less, and against any depth-0 store, a quiescence bound or a kept move.
                if depth < hit.depth && (bound != Bound::Exact || depth == 0) {
                    return;
                }
                slot.write(key, fresh);
                return;
            }
            let worth = i32::from(hit.depth)
                - AGE_PENALTY * i32::from(age_distance(generation, entry.age()));
            if worth < worst {
                worst = worth;
                victim = i;
            }
        }
        // A depth-0 store says less than a deeper one, so it takes no slot still holding one.
        if depth == 0 && worst > 0 {
            return;
        }
        bucket.slots[victim].write(key, fresh);
    }

    /// Asks the processor for the bucket `key` probes, so the probe that follows finds it in cache.
    /// A hint, which reads and changes nothing a probe can see.
    #[inline]
    pub fn touch(&self, key: u64) {
        if let Some(bucket) = self.bucket(key) {
            cadence_unsafe::prefetch(bucket);
        }
    }

    #[inline]
    fn bucket(&self, key: u64) -> Option<&Bucket> {
        self.buckets.get(bucket_index(key, self.buckets.len()))
    }
}

/// Every slot as a new table holds it.
fn empty(buckets: &[Bucket]) {
    for bucket in buckets {
        for slot in &bucket.slots {
            slot.xor_key.store(0, Ordering::Relaxed);
            slot.data.store(0, Ordering::Relaxed);
        }
    }
}

/// The high half of `key * buckets`, which spreads a key over any bucket count, not only a power of
/// two.
#[inline]
fn bucket_index(key: u64, buckets: usize) -> usize {
    ((u128::from(key) * buckets as u128) >> 64) as usize
}

/// Generations between `now` and `then`, on the six-bit ring.
#[inline]
const fn age_distance(now: u8, then: u8) -> u8 {
    now.wrapping_sub(then) & AGE_MASK
}

#[cfg(kani)]
mod proofs {
    use super::*;

    fn bound() -> Bound {
        match kani::any::<u8>() % 3 {
            0 => Bound::Lower,
            1 => Bound::Upper,
            _ => Bound::Exact,
        }
    }

    /// An entry decodes to what built it, its age masked to six bits, its evaluation held where it
    /// is in reach of the field and none otherwise.
    #[kani::proof]
    fn an_entry_decodes_to_what_built_it() {
        let mv = Move::from_bits(kani::any());
        let (score, depth, age, pv) = (kani::any(), kani::any(), kani::any(), kani::any());
        let eval: i32 = kani::any();
        let bound = bound();
        let plain = Entry::new(mv, score, depth, bound, age, pv);
        assert!(plain.to_bits() >> EVAL_SHIFT == 0);
        let entry = plain.with_eval(eval);
        let held = (-MAX_STORED_EVAL..=MAX_STORED_EVAL).contains(&eval);
        let hit = Hit {
            mv,
            score,
            depth,
            bound,
            pv,
            eval: held.then_some(eval as i16),
        };
        assert!(entry.decode() == Some(hit));
        assert!(entry.age() == age & AGE_MASK);
    }

    /// A refresh moves the age and keeps every other bit.
    #[kani::proof]
    fn a_refresh_moves_only_the_age() {
        let (bits, age): (u64, u8) = (kani::any(), kani::any());
        let refreshed = Entry::from_bits(bits).with_age(age);
        let rest = !((AGE_MASK as u64) << AGE_SHIFT);
        assert!(refreshed.age() == age & AGE_MASK);
        assert!(refreshed.to_bits() & rest == bits & rest);
    }

    /// A slot read back answers the key it was written under and no other.
    #[kani::proof]
    fn a_slot_answers_only_its_own_key() {
        let (key, other, data): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
        let slot = Slot::empty();
        slot.write(key, Entry::from_bits(data));
        let (word0, word1) = slot.read();
        assert!(verify(word0, word1, key) == Entry::from_bits(data).decode());
        assert!(other == key || verify(word0, word1, other).is_none());
    }

    /// Every key lands in a bucket of a table of one to four buckets, and in none of an empty one.
    #[kani::proof]
    #[kani::unwind(6)]
    fn every_key_lands_in_a_bucket() {
        let buckets: usize = kani::any();
        kani::assume((1..=4).contains(&buckets));
        let table = Table::with_buckets(buckets).expect("a table of at most four buckets");
        assert!(table.bucket(kani::any()).is_some());
        let empty = Table::with_buckets(0).expect("a table of no buckets");
        assert!(empty.bucket(kani::any()).is_none());
    }

    /// Every address the prefetch is given is a bucket inside the table's own allocation.
    #[kani::proof]
    #[kani::unwind(6)]
    fn every_prefetched_bucket_lies_inside_the_table() {
        let buckets: usize = kani::any();
        kani::assume((1..=4).contains(&buckets));
        let table = Table::with_buckets(buckets).expect("a table of at most four buckets");
        let bucket = table.bucket(kani::any()).expect("a bucket");
        assert!(
            table
                .buckets
                .as_ptr_range()
                .contains(&std::ptr::from_ref(bucket))
        );
        table.touch(kani::any());
    }

    /// Every key's index is below the bucket count, for every count up to the largest table's.
    #[kani::proof]
    fn every_key_indexes_inside_a_table_of_any_size() {
        // The largest table holds 2^32 buckets, so a count is one more than a 32-bit value; built
        // that way, the multiplier is only as wide as a count can be.
        assert!(MAX_HASH_MB * (1 << 20) / size_of::<Bucket>() == 1 << 32);
        let buckets = kani::any::<u32>() as usize + 1;
        assert!(bucket_index(kani::any(), buckets) < buckets);
    }
}
