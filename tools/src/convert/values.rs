// SPDX-License-Identifier: GPL-3.0-or-later

//! The values files beside a conversion: one a chunk, held to the chunk it names and to that
//! chunk's games before a value is read, and how far a value's win chance lies from a score's.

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

/// The slope, in centipawns, both win chances are read at.
pub(super) const SLOPE: f64 = 400.0;
/// A disagreement is counted in thousandths of a win chance, none to the whole of it.
pub(super) const TOP: usize = 1_000;

/// A directory of values files of one kind and each one read from it, by chunk name.
pub(super) struct Source {
    dir: PathBuf,
    kind: u8,
    read: Vec<(String, [u8; 32])>,
}

/// A kind of value as a refusal names it.
fn described(kind: u8) -> &'static str {
    match kind {
        HANDCRAFTED => "the handcrafted evaluation",
        PROVEN => "the tables' proven results",
        _ => "the re-searched scores",
    }
}

/// What a value of `kind` must be, where `value` is not one: a proven result is a win, a draw, a
/// loss or none, and a re-searched score is short of the decided scores, a decided side or none.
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

/// The values files read beside the games: the handcrafted evaluations, the tables' proven results
/// and the re-searched scores, each where the conversion was given a directory of them.
pub(super) struct Sources {
    pub(super) values: Option<Source>,
    pub(super) proven: Option<Source>,
    pub(super) researched: Option<Source>,
}

impl Source {
    /// A source of values of `kind` from `dir`, where a directory is given.
    pub(super) fn new(dir: Option<&Path>, kind: u8) -> Option<Source> {
        Some(Source {
            dir: dir?.to_path_buf(),
            kind,
            read: Vec::new(),
        })
    }

    /// A chunk's values, one list a game in the chunk's order.
    ///
    /// # Errors
    ///
    /// A file that is missing, does not read, holds another kind of value, names another chunk,
    /// whose games or moves are not the chunk's, or holding a proven result that names no outcome.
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

    /// One SHA-256 over every file read, by name, whatever order they were read in.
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

/// The distance between the win chance of a score and of a value scaled by `scale` per mille, in
/// thousandths. Arithmetic alone, as the logistic is, so every host counts a position alike.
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

/// Whether a draw keeps a position `gap` thousandths apart: `floor` percent of those not apart at
/// all, rising in a straight line to every one at `full` thousandths or more.
pub(super) fn kept_at(gap: u16, (floor, full): (u8, u16), draw: u64) -> bool {
    let (floor, full) = (u64::from(floor), u64::from(full));
    let risen = (100 - floor) * 1_000 * u64::from(gap).min(full) / full;
    draw % 100_000 < floor * 1_000 + risen
}

/// Whether a position this far apart trains twice, where a bar is set and it reaches it.
pub(super) fn twice(gap: Option<u16>, bar: Option<u16>) -> bool {
    matches!((gap, bar), (Some(gap), Some(bar)) if gap >= bar)
}

/// The smallest disagreement that `percent` of the counted positions do not pass.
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

    /// Of a hundred thousand draws, those that keep a position this far apart.
    fn kept_of(gap: u16, rule: (u8, u16)) -> usize {
        (0..100_000).filter(|&d| kept_at(gap, rule, d)).count()
    }

    /// Equal chances are no distance apart, a won score against a lost value the whole of it, and
    /// the scale is applied to the value alone.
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

    /// At the floor a position not apart is kept in that share of draws, one at the full distance
    /// or past it always, and one halfway at the share halfway between.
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
