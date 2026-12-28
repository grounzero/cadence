// SPDX-License-Identifier: GPL-3.0-or-later

//! Reads the values files given beside a conversion. Each file holds one number for every move of
//! one chunk, and is checked against that chunk before a number is used.

use std::fs;
use std::path::{Path, PathBuf};

use cadence_dataset::chunk::GameRecord;
use cadence_dataset::constants::DECIDED_BOUND;
use cadence_dataset::sha256::{Sha256, hex, sha256};
use cadence_dataset::values::{
    DECIDED_LOSS, DECIDED_WIN, HANDCRAFTED, PROVEN, RESEARCHED, UNPROVEN, UNSEARCHED, Values,
    values_name,
};

use super::filter::logistic;

/// The slope, in centipawns, that turns a score or a value into a win chance.
pub(super) const SLOPE: f64 = 400.0;
/// A gap between two win chances is counted in thousandths, so this is the largest there can be.
pub(super) const TOP: usize = 1_000;

pub(super) struct Source {
    dir: PathBuf,
    kind: u8,
    read: Vec<(String, [u8; 32])>,
}

fn described(kind: u8) -> &'static str {
    match kind {
        HANDCRAFTED => "the handcrafted evaluation",
        PROVEN => "the tables' proven results",
        _ => "the re-searched scores",
    }
}

/// Returns what `value` should have been, if it is one that no file of this `kind` may hold.
fn odd(kind: u8, value: i16) -> Option<&'static str> {
    let marker = matches!(value, UNSEARCHED | DECIDED_WIN | DECIDED_LOSS);
    match kind {
        PROVEN if !matches!(value, -1..=1 | UNPROVEN) => Some("a proven result"),
        RESEARCHED if !marker && value.unsigned_abs() >= DECIDED_BOUND.unsigned_abs() => {
            Some("a re-searched score")
        }
        _ => None,
    }
}

pub(super) struct Sources {
    pub(super) values: Option<Source>,
    pub(super) proven: Option<Source>,
    pub(super) researched: Option<Source>,
}

impl Source {
    pub(super) fn new(dir: Option<&Path>, kind: u8) -> Option<Source> {
        Some(Source {
            dir: dir?.to_path_buf(),
            kind,
            read: Vec::new(),
        })
    }

    /// Returns one list for each game, in the chunk's order.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be read, holds another kind of value, was made from another chunk,
    /// does not match the chunk's games and moves, or holds a value its kind cannot have.
    pub(super) fn of(
        &mut self,
        chunk: &str,
        chunk_sha: &str,
        records: &[GameRecord],
    ) -> Result<Vec<Vec<i16>>, String> {
        let name = values_name(chunk);
        let bytes = fs::read(self.dir.join(&name)).map_err(|e| format!("{name}: {e}"))?;
        let values = Values::read(&bytes).map_err(|e| format!("{name}: {e}"))?;
        if values.what != self.kind {
            return Err(format!(
                "{name}: values of kind {}, not {}",
                values.what,
                described(self.kind)
            ));
        }
        let named = hex(&values.chunk);
        if named != chunk_sha {
            return Err(format!(
                "{name}: made from a chunk of SHA-256 {named}, and {chunk} is {chunk_sha}"
            ));
        }
        if values.games.len() != records.len() {
            return Err(format!(
                "{name}: {} games, and {chunk} holds {}",
                values.games.len(),
                records.len()
            ));
        }
        for (game, record) in values.games.iter().zip(records) {
            if game.len() != record.moves.len() {
                return Err(format!(
                    "{name}: game {} has {} values for {} moves",
                    record.index,
                    game.len(),
                    record.moves.len()
                ));
            }
        }
        for &value in values.games.iter().flatten() {
            if let Some(should) = odd(self.kind, value) {
                return Err(format!("{name}: {value} is not {should}"));
            }
        }
        self.read.push((name, sha256(&bytes)));
        Ok(values.games)
    }

    /// Sorts the files by name first, so that the digest does not depend on the order they were
    /// read in.
    pub(super) fn digest(&mut self) -> String {
        self.read.sort_unstable();
        let mut hash = Sha256::new();
        for (name, sha) in &self.read {
            hash.update(name.as_bytes());
            hash.update(sha);
        }
        hex(&hash.finish())
    }
}

/// Returns the gap between the two win chances, in thousandths, after scaling `value` by `scale`
/// thousandths. It uses plain arithmetic, as `logistic` does, so that every host counts a position
/// alike.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a distance between two chances, times a thousand and rounded, is 0 to 1,000"
)]
pub(super) fn apart(score: i16, value: i16, scale: u16) -> u16 {
    let scaled = f64::from(value) * f64::from(scale) / 1_000.0;
    let distance = (logistic(f64::from(score) / SLOPE) - logistic(scaled / SLOPE)).abs();
    (distance * 1_000.0 + 0.5) as u16
}

/// Keeps `floor` percent of the positions with no gap, rising in a straight line to all of them at
/// a gap of `full` thousandths.
pub(super) fn kept_at(gap: u16, (floor, full): (u8, u16), draw: u64) -> bool {
    let (floor, full) = (u64::from(floor), u64::from(full));
    let risen = (100 - floor) * 1_000 * u64::from(gap).min(full) / full;
    draw % 100_000 < floor * 1_000 + risen
}

pub(super) fn twice(gap: Option<u16>, bar: Option<u16>) -> bool {
    matches!((gap, bar), (Some(gap), Some(bar)) if gap >= bar)
}

/// Returns the smallest gap that `percent` of the positions do not pass.
pub(super) fn percentile(counts: &[u64], percent: u64) -> usize {
    let total: u64 = counts.iter().sum();
    let wanted = (total * percent).div_ceil(100).max(1);
    let mut below = 0;
    for (gap, &n) in counts.iter().enumerate() {
        below += n;
        if below >= wanted {
            return gap;
        }
    }
    counts.len().saturating_sub(1)
}

#[cfg(test)]
mod tests {
    use super::{TOP, apart, kept_at, percentile, twice};

    fn kept_of(gap: u16, rule: (u8, u16)) -> usize {
        (0..100_000).filter(|&d| kept_at(gap, rule, d)).count()
    }

    #[test]
    fn a_gap_is_the_distance_between_two_win_chances() {
        assert_eq!(apart(0, 0, 1_000), 0);
        assert_eq!(apart(250, 250, 1_000), 0);
        assert_eq!(apart(250, 125, 2_000), 0);
        assert_eq!(usize::from(apart(16_000, -16_000, 1_000)), TOP);
        assert_eq!(apart(400, 0, 1_000), 231);
        assert_eq!(apart(0, 400, 1_000), 231);
        assert_eq!(apart(0, 200, 2_000), 231);
    }

    #[test]
    fn the_share_kept_rises_in_a_straight_line_from_the_floor() {
        assert_eq!(kept_of(0, (25, 200)), 25_000);
        assert_eq!(kept_of(100, (25, 200)), 62_500);
        assert_eq!(kept_of(200, (25, 200)), 100_000);
        assert_eq!(kept_of(900, (25, 200)), 100_000);
        assert_eq!(kept_of(0, (100, 1)), 100_000);
    }

    #[test]
    fn a_position_trains_twice_only_at_the_bar_or_past_it() {
        assert!(twice(Some(300), Some(300)));
        assert!(!twice(Some(299), Some(300)));
        assert!(!twice(Some(900), None));
        assert!(!twice(None, Some(1)));
    }

    #[test]
    fn a_percentile_is_the_smallest_gap_that_share_does_not_pass() {
        let mut counts = vec![0_u64; TOP + 1];
        counts[3] = 50;
        counts[10] = 40;
        counts[700] = 10;
        assert_eq!(percentile(&counts, 50), 3);
        assert_eq!(percentile(&counts, 51), 10);
        assert_eq!(percentile(&counts, 90), 10);
        assert_eq!(percentile(&counts, 95), 700);
        assert_eq!(percentile(&[0, 0, 0], 50), 2);
    }
}
