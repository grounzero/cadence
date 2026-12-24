// SPDX-License-Identifier: GPL-3.0-or-later

//! The two-pass shuffle on disk: records dealt to bucket files, each shuffled whole and appended.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write as _};
use std::path::{Path, PathBuf};

use cadence_core::random::Rng;
use cadence_dataset::sha256::Sha256;
use cadence_dataset::trainer::RECORD_LEN;

/// Files each split's records are dealt to as they are kept, each read whole later: about 0.5 GB
/// a training bucket at two billion positions, and 144 files open, inside a default limit of 256.
pub(super) const TRAIN_BUCKETS: usize = 128;
pub(super) const HOLDOUT_BUCKETS: usize = 16;

/// A two-pass shuffle: each record dealt to a bucket by a seeded draw, then each bucket shuffled
/// whole and appended in turn, a uniform permutation when the deal and each shuffle are.
pub(super) struct Buckets {
    pub(super) dir: PathBuf,
    pub(super) files: Vec<BufWriter<File>>,
    pub(super) counts: Vec<u64>,
    pub(super) deal: Rng,
}

impl Buckets {
    pub(super) fn new(dir: &Path, n: usize, seed: u64) -> Result<Buckets, String> {
        let failed = |e: io::Error| format!("{}: {e}", dir.display());
        fs::create_dir_all(dir).map_err(failed)?;
        let files = (0..n)
            .map(|i| File::create(dir.join(format!("{i:04}"))).map(BufWriter::new))
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        Ok(Buckets {
            dir: dir.to_path_buf(),
            files,
            counts: vec![0; n],
            deal: Rng::new(seed),
        })
    }

    pub(super) fn push(&mut self, record: &[u8; RECORD_LEN]) -> Result<(), String> {
        let b = self.deal.below(self.files.len());
        self.files[b]
            .write_all(record)
            .map_err(|e| format!("{}: {e}", self.dir.display()))?;
        self.counts[b] += 1;
        Ok(())
    }

    pub(super) fn len(&self) -> u64 {
        self.counts.iter().sum()
    }

    /// Each bucket shuffled with `rng` and appended to `out` in turn, then removed; the file is
    /// synced and its SHA-256 returned.
    pub(super) fn drain(self, out: &Path, rng: &mut Rng) -> Result<[u8; 32], String> {
        let failed = |e: io::Error| format!("{}: {e}", out.display());
        let n = self.files.len();
        for file in self.files {
            file.into_inner()
                .map_err(|e| format!("{}: {}", self.dir.display(), e.error()))?;
        }
        let mut writer = BufWriter::new(File::create(out).map_err(failed)?);
        let mut hash = Sha256::new();
        for i in 0..n {
            let path = self.dir.join(format!("{i:04}"));
            let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let mut records = bytes.as_chunks::<RECORD_LEN>().0.to_vec();
            drop(bytes);
            shuffle(&mut records, rng);
            for record in &records {
                hash.update(record);
                writer.write_all(record).map_err(failed)?;
            }
            fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        let file = writer.into_inner().map_err(|e| failed(e.into_error()))?;
        file.sync_all().map_err(failed)?;
        fs::remove_dir(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
        Ok(hash.finish())
    }
}

/// Fisher-Yates from the recorded seed, so the same seed gives the same bytes.
pub(super) fn shuffle<T>(items: &mut [T], rng: &mut Rng) {
    for i in (1..items.len()).rev() {
        let j = rng.below(i + 1);
        items.swap(i, j);
    }
}

#[cfg(test)]
mod tests {
    use cadence_core::random::Rng;
    use cadence_dataset::sha256::sha256;
    use cadence_dataset::trainer::RECORD_LEN;

    use super::Buckets;

    /// Every record dealt and drained comes out once, in an order its two seeds fix, and the digest
    /// returned is the file's.
    #[test]
    fn buckets_return_every_record_once_in_an_order_the_seeds_fix() {
        let dir =
            std::env::temp_dir().join(format!("cadence-convert-buckets-{}", std::process::id()));
        let records: Vec<[u8; RECORD_LEN]> = (0..1_000u32)
            .map(|i| {
                let mut record = [0; RECORD_LEN];
                record[..4].copy_from_slice(&i.to_le_bytes());
                record
            })
            .collect();
        let drained = |deal: u64, shuffle: u64, name: &str| {
            let mut buckets = Buckets::new(&dir.join(name), 7, deal).expect("buckets");
            for record in &records {
                buckets.push(record).expect("pushes");
            }
            assert_eq!(buckets.len(), 1_000);
            let out = dir.join(format!("{name}.bin"));
            let digest = buckets.drain(&out, &mut Rng::new(shuffle)).expect("drains");
            let bytes = std::fs::read(&out).expect("reads");
            assert_eq!(digest, sha256(&bytes));
            assert!(!dir.join(name).exists(), "the buckets were left behind");
            bytes
        };
        let (first, again, reshuffled, redealt) = (
            drained(1, 2, "a"),
            drained(1, 2, "b"),
            drained(1, 3, "c"),
            drained(4, 2, "d"),
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(first, again, "the same seeds gave another order");
        assert_ne!(
            first, reshuffled,
            "another shuffle seed gave the same order"
        );
        assert_ne!(first, redealt, "another deal seed gave the same order");
        let sorted = |bytes: &[u8]| {
            let mut all: Vec<&[u8]> = bytes.chunks(RECORD_LEN).collect();
            all.sort_unstable();
            all.concat()
        };
        let original = sorted(&records.concat());
        for out in [&first, &reshuffled, &redealt] {
            assert_eq!(sorted(out), original, "a record was lost or repeated");
        }
    }

    /// Three records through four buckets come out in each of their six orders about as often.
    #[test]
    fn the_two_pass_shuffle_is_uniform_over_three_records() {
        let dir =
            std::env::temp_dir().join(format!("cadence-convert-uniform-{}", std::process::id()));
        let mut seen = std::collections::BTreeMap::new();
        for seed in 0..1_200u64 {
            let mut buckets = Buckets::new(&dir.join("b"), 4, seed).expect("buckets");
            for i in 0..3u8 {
                buckets.push(&[i; RECORD_LEN]).expect("pushes");
            }
            let out = dir.join("out.bin");
            buckets.drain(&out, &mut Rng::new(!seed)).expect("drains");
            let order: Vec<u8> = std::fs::read(&out)
                .expect("reads")
                .chunks(RECORD_LEN)
                .map(|r| r[0])
                .collect();
            *seen.entry(order).or_insert(0u32) += 1;
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(seen.len(), 6, "{seen:?}");
        // 200 each is expected, its standard deviation about 13.
        for (order, n) in &seen {
            assert!((140..=260).contains(n), "{order:?} came {n} times in 1,200");
        }
    }
}
