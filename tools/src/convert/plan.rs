// SPDX-License-Identifier: GPL-3.0-or-later

//! The first read of the chunks: which games are converted, the repeats dropped, and how a game
//! is numbered and sampled.

use std::collections::BTreeMap;
use std::fs;

use cadence_core::random::Rng;
use cadence_dataset::chunk::{Chunk, GameRecord, Header, game_key};

use super::counts::Game;
use super::dataset::{Dataset, check_provenance};
use super::shuffle::shuffle;
use super::values::Sources;

/// A kind's games may repeat an earlier game from another seed up to one in this many, where chance
/// gives standard starts about one in sixty thousand at two million games, rising with the count.
/// Past it the seeds are suspect and the conversion refuses.
const REPEAT_BAR: u64 = 1_000;

/// Games of one start kind read, and those dropped as repeating an earlier game from another seed.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Repeats {
    pub(super) read: u64,
    pub(super) dropped: u64,
}

/// What the first read of the chunks decides: whether each game, in reading order, is converted,
/// and the repeats it dropped.
pub(super) struct GamePlan {
    pub(super) chosen: Vec<bool>,
    pub(super) repeats: [Repeats; 2],
    /// The moves of the chosen training games, more than the training positions any filter keeps.
    pub(super) train_moves: u64,
    /// Each chunk's first game in `chosen`, in reading order.
    pub(super) starts: Vec<usize>,
}

/// Every chunk read once to choose the games: no run seed and chunk index twice, and no game copied.
/// A game repeating an earlier one from another seed is kept once, up to `REPEAT_BAR`.
pub(super) fn plan_games(
    sets: &[Dataset],
    share: Option<u8>,
    every: u32,
) -> Result<GamePlan, String> {
    let mut chunks: BTreeMap<(u64, u32), String> = BTreeMap::new();
    let mut names: Vec<&str> = Vec::new();
    let mut keys: BTreeMap<[u8; 16], (usize, u32, u64)> = BTreeMap::new();
    let mut repeats = [Repeats::default(); 2];
    let (mut chosen, mut kinds) = (Vec::new(), Vec::new());
    // Each game's moves where it trains, and none where it is held out.
    let mut trains = Vec::new();
    let mut starts = Vec::new();
    for set in sets {
        for (name, _) in &set.chunks {
            let bytes = fs::read(set.dir.join(name)).map_err(|e| format!("{name}: {e}"))?;
            let chunk = Chunk::read(&bytes).map_err(|e| format!("{name}: {e}"))?;
            check_provenance(set, name, &chunk.header)?;
            let at = (chunk.header.run_seed, chunk.header.chunk_index);
            if let Some(first) = chunks.insert(at, name.clone()) {
                return Err(format!(
                    "{first} and {name} carry run seed {:016x} and chunk index {}",
                    at.0, at.1
                ));
            }
            names.push(name.as_str());
            starts.push(chosen.len());
            for record in &chunk.records {
                let key = game_key(record);
                let kind = &mut repeats[usize::from(record.kind)];
                kind.read += 1;
                kinds.push(record.kind);
                let number = game_number(&chunk.header, record.index);
                let held = every > 0 && number.is_multiple_of(u64::from(every));
                trains.push(if held { 0 } else { record.moves.len() as u64 });
                if let Some(&(first, index, seed)) = keys.get(&key) {
                    if seed == record.seed {
                        return Err(format!(
                            "{name} game {} is the same game as {} game {index}",
                            record.index, names[first]
                        ));
                    }
                    kind.dropped += 1;
                    chosen.push(false);
                    continue;
                }
                keys.insert(key, (names.len() - 1, record.index, record.seed));
                chosen.push(true);
            }
        }
    }
    for (name, kind) in ["uniform", "standard"].iter().zip(&repeats) {
        if kind.dropped * REPEAT_BAR > kind.read {
            return Err(format!(
                "{} of {} {name} games repeat an earlier game from another seed, more than one in \
                 {REPEAT_BAR}",
                kind.dropped, kind.read
            ));
        }
    }
    subsample(&mut chosen, &kinds, share);
    let train_moves = chosen
        .iter()
        .zip(&trains)
        .filter(|&(&c, _)| c)
        .map(|(_, &m)| m)
        .sum();
    Ok(GamePlan {
        chosen,
        repeats,
        train_moves,
        starts,
    })
}

/// The chosen games, each chunk read again so one chunk's games are in memory at a time; with
/// `order`, the chunks and each chunk's games are visited in that seed's shuffle, not as read.
/// Each chunk's values files, of each kind `sources` reads, are read beside it and every game
/// carries its own.
pub(super) fn for_each_game(
    sets: &[Dataset],
    plan: &GamePlan,
    order: Option<u64>,
    sources: &mut Sources,
    mut each: impl FnMut(Game) -> Result<(), String>,
) -> Result<(), String> {
    let changed = || "a chunk changed between its two reads".to_string();
    let mut visits = Vec::new();
    for (dataset, set) in sets.iter().enumerate() {
        for (name, sha) in &set.chunks {
            let k = visits.len();
            let start = *plan.starts.get(k).ok_or_else(changed)?;
            let next = plan.starts.get(k + 1).copied();
            let end = next.unwrap_or(plan.chosen.len());
            visits.push((dataset, set, name, sha, start, end));
        }
    }
    if visits.len() != plan.starts.len() {
        return Err(changed());
    }
    let mut rng = order.map(Rng::new);
    if let Some(rng) = rng.as_mut() {
        shuffle(&mut visits, rng);
    }
    for (dataset, set, name, sha, start, end) in visits {
        let bytes = fs::read(set.dir.join(name)).map_err(|e| format!("{name}: {e}"))?;
        let Chunk {
            header, records, ..
        } = Chunk::read(&bytes).map_err(|e| format!("{name}: {e}"))?;
        if records.len() != end - start {
            return Err(format!("{name} changed between its two reads"));
        }
        let mut lists = match sources.values.as_mut() {
            Some(source) => Some(source.of(name, sha, &records)?),
            None => None,
        };
        let mut proven = match sources.proven.as_mut() {
            Some(source) => Some(source.of(name, sha, &records)?),
            None => None,
        };
        let mut researched = match sources.researched.as_mut() {
            Some(source) => Some(source.of(name, sha, &records)?),
            None => None,
        };
        let mut at: Vec<usize> = (0..records.len()).collect();
        if let Some(rng) = rng.as_mut() {
            shuffle(&mut at, rng);
        }
        let mut records: Vec<Option<GameRecord>> = records.into_iter().map(Some).collect();
        for i in at {
            let record = records
                .get_mut(i)
                .and_then(Option::take)
                .ok_or_else(changed)?;
            if *plan.chosen.get(start + i).ok_or_else(changed)? {
                each(Game {
                    dataset,
                    chunk: name.clone(),
                    number: game_number(&header, record.index),
                    values: lists.as_mut().map(|all| std::mem::take(&mut all[i])),
                    proven: proven.as_mut().map(|all| std::mem::take(&mut all[i])),
                    researched: researched.as_mut().map(|all| std::mem::take(&mut all[i])),
                    record,
                })?;
            }
        }
    }
    Ok(())
}

/// A game's place in its run, from its chunk's place and its own within the chunk.
fn game_number(header: &Header, index: u32) -> u64 {
    u64::from(header.chunk_index) * u64::from(header.games_planned) + u64::from(index)
}

/// Chosen games of the more common kind dropped from the end until the standard share is the one
/// asked, or every game kept when none is asked.
fn subsample(chosen: &mut [bool], kinds: &[u8], share: Option<u8>) {
    let Some(share) = share else {
        return;
    };
    let standard = chosen
        .iter()
        .zip(kinds)
        .filter(|&(&c, &k)| c && k == 1)
        .count() as u64;
    let uniform = chosen.iter().filter(|&&c| c).count() as u64 - standard;
    let (p, q) = (u64::from(share), 100 - u64::from(share));
    // Keep (u', s') with s' * q == u' * p, each at most what there is.
    let (keep_uniform, keep_standard) = if standard * q > uniform * p {
        (uniform, (uniform * p).checked_div(q).unwrap_or(standard))
    } else {
        ((standard * q).checked_div(p).unwrap_or(uniform), standard)
    };
    let (mut u, mut s) = (0, 0);
    for (c, &k) in chosen.iter_mut().zip(kinds) {
        if !*c {
            continue;
        }
        *c = if k == 1 {
            s += 1;
            s <= keep_standard
        } else {
            u += 1;
            u <= keep_uniform
        };
    }
}

#[cfg(test)]
mod tests {
    use cadence_dataset::chunk::Header;

    use super::super::tests::test_header;
    use super::game_number;

    /// A game's number is its place in the run whatever size the run's chunks are, so the holdout
    /// takes every tenth game of the run and not every tenth of each chunk.
    #[test]
    fn a_games_number_is_its_place_in_the_run_at_any_chunk_size() {
        for chunk_games in [1_u32, 5, 1_000] {
            let games = 2 * chunk_games.max(10);
            let numbers: Vec<u64> = (0..games)
                .map(|g| {
                    let header = Header {
                        chunk_index: g / chunk_games,
                        games_planned: chunk_games,
                        ..test_header()
                    };
                    game_number(&header, g % chunk_games)
                })
                .collect();
            let first_wrong = numbers.iter().zip(0..).position(|(&n, g)| n != g);
            assert_eq!(first_wrong, None, "chunks of {chunk_games}");
        }
    }
}
