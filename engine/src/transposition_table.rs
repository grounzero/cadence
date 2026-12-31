// SPDX-License-Identifier: GPL-3.0-or-later

//! A table of search results, found by the position's Zobrist key, that every search thread reads
//! and writes without a lock. Each bucket holds four results in one 64-byte cache line.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use cadence_core::Move;

use crate::score::{self, Score};

/// The `Hash` size when the GUI sets none, which is also the size used in tests at the short time
/// control.
pub const DEFAULT_HASH_MB: usize = 16;

/// One mebibyte is 16,384 buckets, too few to help much but enough to work.
pub const MIN_HASH_MB: usize = 1;

/// 256 GiB, more than any machine the engine is tested on has. A size the machine cannot give is
/// refused and does not stop the engine.
pub const MAX_HASH_MB: usize = 1 << 18;

/// [`Table::clear_with`] starts a thread only for at least this many buckets, which is four
/// mebibytes, because fewer are not worth starting one for.
const CLEAR_CHUNK: usize = 1 << 16;

/// Four slots of sixteen bytes fill one cache line, so searching a whole bucket costs one cache
/// miss.
const SLOTS: usize = 4;

/// How many buckets [`Table::hashfull`] looks at. They hold a thousand slots, so the number in use
/// is already the count per thousand that UCI asks for.
const SAMPLE_BUCKETS: usize = 250;

/// When a full bucket must give up a result, each search that has started since the result was
/// stored counts against it as much as this many plies of depth.
const AGE_PENALTY: i32 = 8;

const AGE_MASK: u8 = 0x3F;

/// A search often proves only that a score is at least or at most some number, so every stored
/// score must say which it is, or it could not be used safely. None of these is zero, because an
/// untouched slot reads as zero.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Bound {
    /// The true score is this or higher.
    Lower = 1,
    /// The true score is this or lower.
    Upper = 2,
    /// The true score is exactly this.
    Exact = 3,
}

/// The number must stay private, because it is counted from the node that stored it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct StoredScore(i16);

impl StoredScore {
    /// Must stay below every score a search returns, so that no real score is taken for it.
    pub const MOVE_ONLY: StoredScore = StoredScore(-32_001);

    #[inline]
    #[must_use]
    pub const fn at(score: Score, ply: usize) -> StoredScore {
        StoredScore(score::to_tt(score, ply))
    }

    #[inline]
    #[must_use]
    pub const fn read(self, ply: usize) -> Option<Score> {
        if self.0 == StoredScore::MOVE_ONLY.0 {
            return None;
        }
        Some(score::from_tt(self.0, ply))
    }

    #[cfg(any(test, feature = "counters"))]
    #[must_use]
    pub const fn from_bits(bits: i16) -> StoredScore {
        StoredScore(bits)
    }

    #[cfg(any(test, feature = "counters"))]
    #[must_use]
    pub const fn to_bits(self) -> i16 {
        self.0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Hit {
    /// Worth trying first even when `depth` is too small for the score to be used, because it was
    /// the best move found before.
    pub mv: Move,
    pub score: StoredScore,
    pub depth: u8,
    pub bound: Bound,
    /// The node's static evaluation before any correction, or `None` where it had none or one too
    /// large to store. It is used again wherever the key is the same, so the evaluation must not
    /// depend on anything the key leaves out, such as the fifty-move count.
    pub eval: Option<i16>,
}

/// One result packed into 64 bits, laid out by the shifts below. Bit 48 is unused, and an
/// evaluation field of zero means that there is none.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Entry(u64);

const MOVE_SHIFT: u32 = 0;
const SCORE_SHIFT: u32 = 16;
const DEPTH_SHIFT: u32 = 32;
const BOUND_SHIFT: u32 = 40;
const AGE_SHIFT: u32 = 42;
const EVAL_SHIFT: u32 = 49;
const EVAL_MASK: u64 = 0x7FFF;
/// Added to an evaluation when it is stored, so that a field of zero can mean there is none.
const EVAL_OFFSET: i32 = 1 << 14;
/// The largest evaluation, for either side, that an entry can hold. A larger one is left out and
/// worked out again from the board.
pub const MAX_STORED_EVAL: i32 = EVAL_OFFSET - 1;

impl Entry {
    /// It has no bound, so [`Entry::decode`] gives `None`.
    pub const EMPTY: Entry = Entry(0);

    /// Only the lowest six bits of `age` are kept.
    #[must_use]
    pub const fn new(mv: Move, score: StoredScore, depth: u8, bound: Bound, age: u8) -> Entry {
        Entry(
            ((mv.to_bits() as u64) << MOVE_SHIFT)
                | ((score.0 as u16 as u64) << SCORE_SHIFT)
                | ((depth as u64) << DEPTH_SHIFT)
                | ((bound as u64) << BOUND_SHIFT)
                | (((age & AGE_MASK) as u64) << AGE_SHIFT),
        )
    }

    /// Adds `eval` to the entry, or leaves it out when it is past `MAX_STORED_EVAL` for either
    /// side.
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

    #[must_use]
    const fn age(self) -> u8 {
        ((self.0 >> AGE_SHIFT) as u8) & AGE_MASK
    }

    /// `None` for an untouched slot, whose bound reads as zero.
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
            score: StoredScore(((self.0 >> SCORE_SHIFT) as u16).cast_signed()),
            depth: (self.0 >> DEPTH_SHIFT) as u8,
            bound,
            eval: match ((self.0 >> EVAL_SHIFT) & EVAL_MASK) as i32 {
                0 => None,
                field => Some((field - EVAL_OFFSET) as i16),
            },
        })
    }
}

/// Threads share the slots without a lock, so the two words read may come from two different
/// writes. This check then fails and the read counts as a miss, where otherwise the search would
/// use another position's result.
#[must_use]
pub fn verify(word0: u64, word1: u64, key: u64) -> Option<Hit> {
    if word0 ^ word1 != key {
        return None;
    }
    Entry::from_bits(word1).decode()
}

/// `xor_key` holds the position's key combined with `data` by XOR, so that [`verify`] can tell
/// whether the two words belong together.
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

    /// The order of these two stores is not what makes sharing safe: under `Relaxed` another thread
    /// may see them in either order, and [`verify`] rejects a mixed pair. Storing the data first
    /// only avoids lengthening the time in which a new key stands beside old data.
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

/// Never resized: a new size needs a new table.
pub struct Table {
    buckets: Box<[Bucket]>,
    generation: AtomicU8,
}

impl Table {
    /// `mb` is rounded down to whole buckets. `None` if the memory cannot be had, because an engine
    /// that stopped when a GUI asked for too much would lose the game.
    #[must_use]
    pub fn new(mb: usize) -> Option<Table> {
        let bytes = mb.checked_mul(1 << 20)?;
        Table::with_buckets(bytes / size_of::<Bucket>())
    }

    #[must_use]
    pub fn clamped_mb(asked: usize) -> usize {
        asked.clamp(MIN_HASH_MB, MAX_HASH_MB)
    }

    /// A table of no buckets stores nothing and finds nothing, so a search with it is a search
    /// without a table.
    #[must_use]
    pub fn with_buckets(buckets: usize) -> Option<Table> {
        let mut v: Vec<Bucket> = Vec::new();
        v.try_reserve_exact(buckets).ok()?;
        cadence_unsafe::ask_for_huge_pages(v.spare_capacity_mut());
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

    /// How many slots in a thousand are in use, judged from the first `SAMPLE_BUCKETS` buckets.
    /// Slots that earlier searches filled count as well, so the number only rises until
    /// [`Table::clear`].
    #[must_use]
    pub fn hashfull(&self) -> u32 {
        let sampled = SAMPLE_BUCKETS.min(self.buckets.len());
        if sampled == 0 {
            return 0;
        }
        let mut used = 0;
        for bucket in &self.buckets[..sampled] {
            for slot in &bucket.slots {
                // The key is not checked, because the question is only whether the slot was ever
                // written.
                let (_, data) = slot.read();
                used += usize::from(Entry::from_bits(data).decode().is_some());
            }
        }
        (used * 1000 / (sampled * SLOTS)) as u32
    }

    /// The bench calls this between positions, so that its node count does not depend on their
    /// order.
    pub fn clear(&self) {
        self.clear_with(1);
    }

    /// Does what [`Table::clear`] does, with up to `threads` threads at once. A thread that cannot
    /// be started leaves its share to the caller, so clearing never fails.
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

    /// Must be called once at the start of each search, so that what earlier searches stored counts
    /// as older.
    pub fn new_search(&self) {
        let next = self.generation.load(Ordering::Relaxed).wrapping_add(1) & AGE_MASK;
        self.generation.store(next, Ordering::Relaxed);
    }

    #[must_use]
    pub fn generation(&self) -> u8 {
        self.generation.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn probe(&self, key: u64) -> Option<Hit> {
        let bucket = self.bucket(key)?;
        for slot in &bucket.slots {
            let (word0, word1) = slot.read();
            if let Some(hit) = verify(word0, word1, key) {
                return Some(hit);
            }
        }
        None
    }

    #[cfg(any(test, feature = "counters"))]
    pub fn store(&self, key: u64, mv: Move, score: i16, depth: u8, bound: Bound) {
        self.store_with_eval(key, mv, StoredScore(score), depth, bound, None);
    }

    pub fn store_with_eval(
        &self,
        key: u64,
        mv: Move,
        score: StoredScore,
        depth: u8,
        bound: Bound,
        eval: Option<i32>,
    ) {
        let Some(bucket) = self.bucket(key) else {
            return;
        };
        let generation = self.generation();
        let mut fresh = Entry::new(mv, score, depth, bound, generation);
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
                // Keep a deeper result when the new one is only a bound, which tells the next probe
                // less. Keep it also when the new one has depth 0, and so is a quiescence bound or
                // a move alone.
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
        // A result of depth 0 says less than a deeper one, so it must not push out a deeper one
        // that is still recent.
        if depth == 0 && worst > 0 {
            return;
        }
        bucket.slots[victim].write(key, fresh);
    }

    /// Asks the processor to start loading the bucket for `key`, so that a probe soon after finds
    /// it in the cache. It is only a hint and cannot change what a probe finds.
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

fn empty(buckets: &[Bucket]) {
    for bucket in buckets {
        for slot in &bucket.slots {
            slot.xor_key.store(0, Ordering::Relaxed);
            slot.data.store(0, Ordering::Relaxed);
        }
    }
}

/// The high half of `key * buckets` spreads the keys evenly over any number of buckets. A bit mask
/// would need a power of two, and a `Hash` of 48 would then use only 32.
#[inline]
fn bucket_index(key: u64, buckets: usize) -> usize {
    ((u128::from(key) * buckets as u128) >> 64) as usize
}

/// A generation is a six-bit number that wraps round, so the difference between two must wrap as
/// well.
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

    #[kani::proof]
    fn an_entry_decodes_to_what_built_it() {
        let mv = Move::from_bits(kani::any());
        let score = StoredScore(kani::any());
        let (depth, age) = (kani::any(), kani::any());
        let eval: i32 = kani::any();
        let bound = bound();
        let plain = Entry::new(mv, score, depth, bound, age);
        assert!(plain.to_bits() >> EVAL_SHIFT == 0);
        let entry = plain.with_eval(eval);
        let held = (-MAX_STORED_EVAL..=MAX_STORED_EVAL).contains(&eval);
        let hit = Hit {
            mv,
            score,
            depth,
            bound,
            eval: held.then_some(eval as i16),
        };
        assert!(entry.decode() == Some(hit));
        assert!(entry.age() == age & AGE_MASK);
    }

    #[kani::proof]
    fn a_slot_answers_only_its_own_key() {
        let (key, other, data): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
        let slot = Slot::empty();
        slot.write(key, Entry::from_bits(data));
        let (word0, word1) = slot.read();
        assert!(verify(word0, word1, key) == Entry::from_bits(data).decode());
        assert!(other == key || verify(word0, word1, other).is_none());
    }

    /// Small tables are enough here, because `every_key_indexes_inside_a_table_of_any_size` proves
    /// the index for every size.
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

    #[kani::proof]
    fn every_key_indexes_inside_a_table_of_any_size() {
        // The largest table holds 2^32 buckets, so a count is written as one more than a 32-bit
        // number. That keeps the multiplication the prover works through as narrow as a count
        // allows.
        assert!(MAX_HASH_MB * (1 << 20) / size_of::<Bucket>() == 1 << 32);
        let buckets = kani::any::<u32>() as usize + 1;
        assert!(bucket_index(kani::any(), buckets) < buckets);
    }
}
