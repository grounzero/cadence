// SPDX-License-Identifier: GPL-3.0-or-later

//! The counts behind a conversion's report, and two hash tables made to be small: `KeySet` holds
//! the positions seen, and `CopyCounts` the copies of each network input.

use std::path::Path;

use cadence_core::random::splitmix64;
use cadence_dataset::chunk::GameRecord;

use super::shuffle::{Buckets, HOLDOUT_BUCKETS, TRAIN_BUCKETS};
use super::values::TOP;

/// The network has eight output layers and picks one by the number of pieces: the first for 2 to 5,
/// the second for 6 to 9, and so on.
pub(super) const BUCKET_PIECES: usize = 4;
pub(super) const OUTPUT_BUCKETS: usize = 8;
/// One more than the most pieces a board holds, so that a piece count can index a row.
pub(super) const PIECE_ROWS: usize = 33;
pub(super) use cadence_dataset::filter::{PLY_BAND, PLY_BANDS};

/// Scores are counted 100 centipawns to a bucket from -2,000 to 2,000, with one more bucket at each
/// end for the rest.
pub(super) const BUCKET: i32 = 100;
pub(super) const SPAN: i32 = 2_000;
const BUCKETS: usize = (2 * SPAN / BUCKET) as usize + 2;

pub(super) struct Game {
    pub(super) dataset: usize,
    pub(super) chunk: String,
    /// Its place in its run, which decides whether the holdout takes it.
    pub(super) number: u64,
    pub(super) record: GameRecord,
    /// One evaluation for each move, if the conversion was given them.
    pub(super) values: Option<Vec<i16>>,
    /// The result the endgame tables prove at each move, if the conversion was given them.
    pub(super) proven: Option<Vec<i16>>,
    /// The re-searched score at each move, if the conversion was given them.
    pub(super) researched: Option<Vec<i16>>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Counts {
    pub(super) games: u64,
    pub(super) held_games: u64,
    pub(super) visited: u64,
    pub(super) outside: u64,
    pub(super) in_check: u64,
    pub(super) noisy: u64,
    pub(super) no_score: u64,
    pub(super) mate: u64,
    pub(super) capped: u64,
    pub(super) swung: u64,
    pub(super) repeated_dropped: u64,
    pub(super) past_copies: u64,
    pub(super) train: u64,
    pub(super) holdout: u64,
    pub(super) within_game: u64,
    pub(super) across_games: u64,
    pub(super) plies: Vec<u64>,
    pub(super) zeros: Vec<u64>,
    pub(super) unscored: Vec<u64>,
    pub(super) scores: Vec<u64>,
    /// Kept positions by piece count, then by the mover's result: a loss, a draw or a win.
    pub(super) results: Vec<[u64; 3]>,
    /// The sum of the kept scores' sizes, by piece count.
    pub(super) magnitudes: Vec<u64>,
    /// By piece count, the positions dropped for being in check, for a noisy move and for a decided
    /// score.
    pub(super) dropped: Vec<[u64; 3]>,
    /// `rule_held` counts the games whose scores met the adjudication rule, as a win and as a draw.
    /// `rule_wrong` counts those among them that ended otherwise.
    pub(super) rule_held: [u64; 2],
    pub(super) rule_wrong: u64,
    pub(super) cut_games: u64,
    pub(super) after_cut: u64,
    pub(super) thinned: u64,
    pub(super) contradicted: u64,
    pub(super) mates_kept: u64,
    /// `agreed` counts the positions dropped because their score and value agree. `second_copies`
    /// counts those written twice because they do not.
    pub(super) agreed: u64,
    pub(super) second_copies: u64,
    /// Kept records by the gap between score and value, in thousandths of a win chance.
    pub(super) gaps: Vec<u64>,
    /// Kept records that took a result the endgame tables prove, by that result. `proven_changed`
    /// counts those whose game ended otherwise, and `proven_mates` those whose own score was a
    /// mate.
    pub(super) proven: [u64; 3],
    pub(super) proven_changed: u64,
    pub(super) proven_mates: u64,
    /// Kept records that took a re-searched score, then those among them whose score decided the
    /// result.
    pub(super) researched: [u64; 2],
}

impl Counts {
    pub(super) fn new() -> Counts {
        Counts {
            plies: vec![0; PLY_BANDS],
            zeros: vec![0; PLY_BANDS],
            unscored: vec![0; PLY_BANDS],
            scores: vec![0; BUCKETS],
            results: vec![[0; 3]; PIECE_ROWS],
            magnitudes: vec![0; PIECE_ROWS],
            dropped: vec![[0; 3]; PIECE_ROWS],
            gaps: vec![0; TOP + 1],
            ..Counts::default()
        }
    }

    /// Every field is named here, so that a field added later cannot be left out of the sum.
    pub(super) fn add(&mut self, other: &Counts) {
        let Counts {
            games,
            held_games,
            visited,
            outside,
            in_check,
            noisy,
            no_score,
            mate,
            capped,
            swung,
            repeated_dropped,
            past_copies,
            train,
            holdout,
            within_game,
            across_games,
            plies,
            zeros,
            unscored,
            scores,
            results,
            magnitudes,
            dropped,
            rule_held,
            rule_wrong,
            cut_games,
            after_cut,
            thinned,
            contradicted,
            mates_kept,
            agreed,
            second_copies,
            gaps,
            proven,
            proven_changed,
            proven_mates,
            researched,
        } = other;
        for (sum, n) in [
            (&mut self.games, games),
            (&mut self.held_games, held_games),
            (&mut self.visited, visited),
            (&mut self.outside, outside),
            (&mut self.in_check, in_check),
            (&mut self.noisy, noisy),
            (&mut self.no_score, no_score),
            (&mut self.mate, mate),
            (&mut self.capped, capped),
            (&mut self.swung, swung),
            (&mut self.repeated_dropped, repeated_dropped),
            (&mut self.past_copies, past_copies),
            (&mut self.train, train),
            (&mut self.holdout, holdout),
            (&mut self.within_game, within_game),
            (&mut self.across_games, across_games),
            (&mut self.rule_wrong, rule_wrong),
            (&mut self.cut_games, cut_games),
            (&mut self.after_cut, after_cut),
            (&mut self.thinned, thinned),
            (&mut self.contradicted, contradicted),
            (&mut self.mates_kept, mates_kept),
            (&mut self.agreed, agreed),
            (&mut self.second_copies, second_copies),
            (&mut self.proven_changed, proven_changed),
            (&mut self.proven_mates, proven_mates),
        ] {
            *sum += n;
        }
        for (sums, ns) in [
            (&mut self.plies, plies),
            (&mut self.zeros, zeros),
            (&mut self.unscored, unscored),
            (&mut self.scores, scores),
            (&mut self.magnitudes, magnitudes),
            (&mut self.gaps, gaps),
        ] {
            for (sum, n) in sums.iter_mut().zip(ns) {
                *sum += n;
            }
        }
        for (sums, ns) in [(&mut self.results, results), (&mut self.dropped, dropped)] {
            for (row, by) in sums.iter_mut().zip(ns) {
                for (sum, n) in row.iter_mut().zip(by) {
                    *sum += n;
                }
            }
        }
        for (sum, n) in self.rule_held.iter_mut().zip(rule_held) {
            *sum += n;
        }
        for (sum, n) in self.proven.iter_mut().zip(proven) {
            *sum += n;
        }
        for (sum, n) in self.researched.iter_mut().zip(researched) {
            *sum += n;
        }
    }
}

const JUDGED: u64 = 100;

pub(super) fn check_holdout(games: u64, held: u64, every: u32) -> Result<(), String> {
    let asked = games / u64::from(every.max(1));
    if asked < JUDGED || (asked / 2..=asked * 2).contains(&held) {
        return Ok(());
    }
    Err(format!(
        "the holdout took {held} of {games} games, where one in {every} was asked for"
    ))
}

pub(super) fn bucket(score: i16) -> usize {
    let s = i32::from(score);
    if s < -SPAN {
        0
    } else if s >= SPAN {
        BUCKETS - 1
    } else {
        usize::try_from((s + SPAN) / BUCKET).unwrap_or(0) + 1
    }
}

/// The records go to disk, but their keys and network inputs stay in memory for the report.
/// `--report-sample` keeps only a part of those.
pub(super) struct Kept {
    pub(super) train: Buckets,
    pub(super) holdout: Buckets,
    pub(super) train_keys: Vec<u64>,
    pub(super) holdout_keys: Vec<u64>,
    /// By start kind. Only the report reads these, and each is sorted once every position is kept.
    pub(super) train_inputs: [Vec<u64>; 2],
    pub(super) holdout_inputs: [Vec<u64>; 2],
    pub(super) copies: Cap,
}

impl Kept {
    pub(super) fn new(dir: &Path, seed: u64, copies: Cap) -> Result<Kept, String> {
        Ok(Kept {
            train: Buckets::new(&dir.join("train"), TRAIN_BUCKETS, splitmix64(seed).0)?,
            holdout: Buckets::new(&dir.join("holdout"), HOLDOUT_BUCKETS, splitmix64(!seed).0)?,
            train_keys: Vec::new(),
            holdout_keys: Vec::new(),
            train_inputs: [Vec::new(), Vec::new()],
            holdout_inputs: [Vec::new(), Vec::new()],
            copies,
        })
    }
}

/// Makes the shard choice independent of the copy table's own hash, so that a shard's keys spread
/// over its whole table.
const SHARD_SALT: u64 = 0x7368_6172_645f_6361;

#[expect(
    clippy::cast_possible_truncation,
    reason = "below the shard count, a usize"
)]
pub(super) fn shard_of(key: u64, shards: usize) -> usize {
    (splitmix64(key ^ SHARD_SALT).0 % shards as u64) as usize
}

/// One bit for each copy offered, in the order they were offered, so they must be read back in the
/// same order.
#[derive(Default)]
pub(super) struct Decisions {
    bits: Vec<u64>,
    len: usize,
    next: usize,
}

impl Decisions {
    pub(super) fn push(&mut self, taken: bool) {
        if self.len.is_multiple_of(64) {
            self.bits.push(0);
        }
        if taken {
            self.bits[self.len / 64] |= 1 << (self.len % 64);
        }
        self.len += 1;
    }

    fn next(&mut self) -> Option<bool> {
        let at = self.next;
        self.next += 1;
        (at < self.len).then(|| self.bits[at / 64] >> (at % 64) & 1 == 1)
    }

    /// An answer left unread means the two passes did not meet the same copies.
    pub(super) fn spent(&self) -> bool {
        self.next == self.len
    }
}

/// `Counted` holds every input in one table. `Decided` holds answers worked out beforehand, one
/// shard of the inputs at a time, which needs less memory.
pub(super) enum Cap {
    Counted(CopyCounts),
    Decided(Vec<Decisions>),
}

impl Cap {
    /// # Errors
    ///
    /// Fails if a shard's answers run out, which means the pass that made them met the copies in
    /// another order.
    pub(super) fn take(&mut self, key: u64, cap: u8) -> Result<bool, String> {
        match self {
            Cap::Counted(table) => Ok(table.take(key, cap)),
            Cap::Decided(shards) => {
                let n = shards.len();
                shards[shard_of(key, n)]
                    .next()
                    .ok_or_else(|| "a shard's copy decisions ran out before its copies".to_string())
            }
        }
    }
}

/// A hash set with open addressing, which takes about 19 bytes a key at most, where a tree set
/// takes several times that. Zero marks an empty slot, so the key zero is kept apart.
pub(super) struct KeySet {
    pub(super) slots: Vec<u64>,
    pub(super) len: usize,
    pub(super) zero: bool,
}

impl KeySet {
    pub(super) fn new() -> KeySet {
        KeySet {
            slots: vec![0; 1 << 16],
            len: 0,
            zero: false,
        }
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "masked below the slot count, a usize"
    )]
    pub(super) fn slot(slots: &[u64], key: u64) -> usize {
        let mask = slots.len() - 1;
        let mut i = (splitmix64(key).0 & mask as u64) as usize;
        while slots[i] != 0 && slots[i] != key {
            i = (i + 1) & mask;
        }
        i
    }

    pub(super) fn contains(&self, key: u64) -> bool {
        if key == 0 {
            return self.zero;
        }
        self.slots[KeySet::slot(&self.slots, key)] == key
    }

    pub(super) fn insert(&mut self, key: u64) -> bool {
        if key == 0 {
            return !std::mem::replace(&mut self.zero, true);
        }
        // The table doubles at 85% full, because linear probing slows sharply beyond that.
        if (self.len + 1) * 20 > self.slots.len() * 17 {
            let mut grown = vec![0; self.slots.len() * 2];
            for &k in self.slots.iter().filter(|&&k| k != 0) {
                let i = KeySet::slot(&grown, k);
                grown[i] = k;
            }
            self.slots = grown;
        }
        let i = KeySet::slot(&self.slots, key);
        if self.slots[i] == key {
            return false;
        }
        self.slots[i] = key;
        self.len += 1;
        true
    }
}

/// A slot takes nine bytes, and the table stays under 85% full. A count stops at the cap, so a cap
/// of 255 fits in a byte.
pub(super) struct CopyCounts {
    pub(super) slots: Vec<u64>,
    pub(super) counts: Vec<u8>,
    pub(super) len: usize,
    pub(super) zero: u8,
}

impl CopyCounts {
    pub(super) fn new() -> CopyCounts {
        CopyCounts::with_capacity(0)
    }

    /// Makes room for `inputs` different keys at once, so that the table doubles only if more
    /// arrive. Doubling holds both tables in memory at the same time.
    pub(super) fn with_capacity(inputs: u64) -> CopyCounts {
        let wanted = usize::try_from(inputs.saturating_mul(20) / 17 + 1).unwrap_or(usize::MAX);
        let n = wanted.max(1 << 16);
        CopyCounts {
            slots: vec![0; n],
            counts: vec![0; n],
            len: 0,
            zero: 0,
        }
    }

    /// Takes the high half of a product to scale the hash to the table, so the table's length need
    /// not be a power of two.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the high half of a product with the slot count is below it, a usize"
    )]
    pub(super) fn slot(slots: &[u64], key: u64) -> usize {
        let n = slots.len();
        let mut i = ((u128::from(splitmix64(key).0) * n as u128) >> 64) as usize;
        while slots[i] != 0 && slots[i] != key {
            i += 1;
            if i == n {
                i = 0;
            }
        }
        i
    }

    /// The count is compared with the cap before it rises, so it never needs a 256th value.
    pub(super) fn take(&mut self, key: u64, cap: u8) -> bool {
        if key == 0 {
            if self.zero >= cap {
                return false;
            }
            self.zero = self.zero.saturating_add(1);
            return true;
        }
        let mut i = CopyCounts::slot(&self.slots, key);
        if self.slots[i] != key {
            if (self.len + 1) * 20 > self.slots.len() * 17 {
                self.double();
                i = CopyCounts::slot(&self.slots, key);
            }
            self.slots[i] = key;
            self.len += 1;
        }
        if self.counts[i] >= cap {
            return false;
        }
        self.counts[i] = self.counts[i].saturating_add(1);
        true
    }

    /// Called only when a new key would pass the load limit, never for a repeat.
    pub(super) fn double(&mut self) {
        let mut slots = vec![0; self.slots.len() * 2];
        let mut counts = vec![0; self.slots.len() * 2];
        for (&k, &n) in self
            .slots
            .iter()
            .zip(&self.counts)
            .filter(|&(&k, _)| k != 0)
        {
            let i = CopyCounts::slot(&slots, k);
            slots[i] = k;
            counts[i] = n;
        }
        self.slots = slots;
        self.counts = counts;
    }
}

/// The overlap compares this start kind's holdout with the training positions of both kinds.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ByInput {
    pub(super) train: usize,
    pub(super) holdout: usize,
    pub(super) overlap: usize,
    /// Positions whose network input had already appeared in the same split and start kind.
    pub(super) train_repeats: usize,
    pub(super) holdout_repeats: usize,
    /// Training positions by how many share their input: 1, 2 to 8, 9 to 64, 65 to 512, and more.
    pub(super) copies: [u64; 5],
}

pub(super) fn repeats(sorted: &[u64]) -> usize {
    sorted.windows(2).filter(|w| w[0] == w[1]).count()
}

/// In the bands of `ByInput::copies`.
pub(super) fn copies(sorted: &[u64]) -> [u64; 5] {
    let mut held = [0; 5];
    for run in sorted.chunk_by(|a, b| a == b) {
        let n = run.len() as u64;
        let band = match n {
            1 => 0,
            2..=8 => 1,
            9..=64 => 2,
            65..=512 => 3,
            _ => 4,
        };
        held[band] += n;
    }
    held
}

#[cfg(test)]
mod tests {
    use cadence_core::random::Rng;

    use super::{BUCKETS, CopyCounts, KeySet, bucket, check_holdout, copies};

    #[test]
    fn a_holdout_far_from_the_share_asked_for_is_refused() {
        for (games, held, every) in [(1_000, 955, 10), (1_000, 5, 10), (40_000, 401, 200)] {
            let refused = check_holdout(games, held, every).expect_err("far from the share");
            assert!(
                refused.contains(&format!("took {held} of {games}")),
                "{refused}"
            );
        }
        for (games, held, every) in [(1_000, 50, 10), (1_000, 200, 10), (40_000, 200, 200)] {
            assert_eq!(check_holdout(games, held, every), Ok(()));
        }
        assert_eq!(check_holdout(990, 990, 10), Ok(()), "too few to judge");
    }

    #[test]
    fn a_score_lands_in_its_hundred_and_the_tails_hold_the_rest() {
        assert_eq!(bucket(-2_001), 0);
        assert_eq!(bucket(-2_000), 1);
        assert_eq!(bucket(-1), 20);
        assert_eq!(bucket(0), 21);
        assert_eq!(bucket(1_999), BUCKETS - 2);
        assert_eq!(bucket(2_000), BUCKETS - 1);
    }

    #[test]
    fn the_key_set_holds_every_key_once_through_growth() {
        let mut set = KeySet::new();
        assert!(set.insert(0));
        assert!(!set.insert(0));
        let mut rng = Rng::new(9);
        let keys: Vec<u64> = (0..200_000).map(|_| rng.next_u64() | 1).collect();
        for &k in &keys {
            assert!(set.insert(k), "{k} was taken as seen");
        }
        for &k in &keys {
            assert!(!set.insert(k), "{k} was taken as new twice");
            assert!(set.contains(k));
        }
        assert!(set.contains(0));
        assert!(!set.contains(2), "an even key was never inserted");
        assert_eq!(set.len, 200_000);
    }

    #[test]
    fn copies_count_positions_by_how_often_their_value_appears() {
        let mut sorted = vec![1, 2, 2, 3, 3, 3];
        sorted.extend(std::iter::repeat_n(4, 9));
        sorted.extend(std::iter::repeat_n(5, 600));
        assert_eq!(copies(&sorted), [1, 5, 9, 0, 600]);
    }

    #[test]
    fn copy_counts_take_each_input_up_to_the_cap_through_growth() {
        let mut counts = CopyCounts::new();
        for round in 1..=4u8 {
            for key in 0..100_000u64 {
                assert_eq!(
                    counts.take(key * 7, 3),
                    round <= 3,
                    "key {} in round {round}",
                    key * 7
                );
            }
        }
        assert!(counts.take(1, 1), "a key never taken has room for one");
        assert!(!counts.take(1, 1));
    }

    /// A count that stopped at 255 and was then compared with a cap of 255 would never pass it, so
    /// every later copy would be taken.
    #[test]
    fn the_256th_copy_is_refused_at_a_cap_of_255() {
        let mut counts = CopyCounts::new();
        for key in [0, 5] {
            assert!((0..255).all(|_| counts.take(key, 255)), "key {key}");
            assert!(!counts.take(key, 255), "key {key}'s 256th copy");
        }
    }

    #[test]
    fn copy_counts_sized_for_their_inputs_never_grow() {
        let n = 300_000u64;
        let mut counts = CopyCounts::with_capacity(n);
        let slots = counts.slots.len();
        assert_eq!(slots as u64, n * 20 / 17 + 1);
        for round in 1..=3u8 {
            for key in 1..=n {
                assert_eq!(
                    counts.take(key * 11, 2),
                    round <= 2,
                    "key {} in round {round}",
                    key * 11
                );
            }
        }
        assert_eq!(counts.slots.len(), slots, "the table grew");
        assert_eq!(counts.len as u64, n);
    }
}
