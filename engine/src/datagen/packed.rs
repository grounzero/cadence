// SPDX-License-Identifier: GPL-3.0-or-later

//! The packed writer: chunks of games under a run seed, closed whole, paused or stopped by files in
//! its directory. A kill leaves a `.tmp` of whole records that `repair` closes.

mod chunk;
mod repair;
mod run;
mod settings;

use cadence_core::rng::Rng;
use cadence_dataset::chunk::{
    GameRecord, KIND_STANDARD, KIND_UNIFORM, NO_SCORE, SCORE_LIMIT, encode_move,
};
use cadence_dataset::sha256::sha256;
use cadence_nnue::AnyNetwork;
use cadence_nnue::net::EMBEDDED;

use super::game::{self, Ending, Outcome};
use super::opening::{self, Probe};
use super::{NODES, game_seed};
use crate::tt::Table;
pub use repair::{repair, repair_with};
pub use run::{Player, Written, run, utc};
pub use settings::{Build, Settings, build_refusal, parse_seed, settings_from_args};

/// The chunk index's seed is the run seed's game seed at that index.
#[must_use]
pub fn chunk_seed(run_seed: u64, chunk_index: u32) -> u64 {
    game_seed(run_seed, u64::from(chunk_index))
}

/// The first draw of a game's stream, made whatever the share so the rest of the stream does not
/// depend on it.
pub fn start_kind(rng: &mut Rng, share: u8) -> u8 {
    if rng.below(100) < usize::from(share) {
        KIND_STANDARD
    } else {
        KIND_UNIFORM
    }
}

/// A function of the chunk seed, the index, the share and the net alone, whatever `tt` held before;
/// the handcrafted evaluation plays where `net` is `None`.
#[must_use]
pub fn play(
    chunk_seed: u64,
    index: u32,
    share: u8,
    stand_pat_fail_soft: bool,
    tt: &Table,
    net: Option<&AnyNetwork>,
) -> GameRecord {
    let probe = |board: &mut _, tt: &Table| game::probe(board, opening::SCREEN_NODES, tt);
    play_with(
        chunk_seed,
        index,
        share,
        stand_pat_fail_soft,
        tt,
        &probe,
        net,
    )
}

/// The net a build ships, of either width, which every game of its runs plays with: `None` where
/// it ships none.
///
/// # Errors
///
/// A shipped net the loader refuses for generating data, a canary's or another dataset's.
pub fn shipped_net() -> Result<Option<AnyNetwork>, String> {
    AnyNetwork::shipped(EMBEDDED)
        .transpose()
        .map_err(|e| format!("the shipped net may not generate data: {e}"))
}

/// The SHA-256 of the net a build ships, and zero where it ships none, as a header names it.
#[must_use]
pub fn shipped_net_sha256() -> [u8; 32] {
    if EMBEDDED.is_empty() {
        [0; 32]
    } else {
        sha256(EMBEDDED)
    }
}

/// `probe` screens a start, so a test can refuse some. The switch reaches the game's searches and
/// not the screen's, so both settings draw the same starts.
///
/// # Panics
///
/// If a score lies outside the record's range, which no finished search gives.
pub fn play_with(
    chunk_seed: u64,
    index: u32,
    share: u8,
    stand_pat_fail_soft: bool,
    tt: &Table,
    probe: &Probe<'_>,
    net: Option<&AnyNetwork>,
) -> GameRecord {
    let seed = game_seed(chunk_seed, u64::from(index));
    let mut rng = Rng::new(seed);
    let kind = start_kind(&mut rng, share);
    let (mut start, refused) =
        opening::next_of_kind(&mut rng, tt, kind == KIND_STANDARD, probe, net);
    let played = game::play_as(&mut start.board, NODES, tt, stand_pat_fail_soft);
    let label = |score: Option<i32>| {
        score.map_or(NO_SCORE, |s| {
            i16::try_from(s)
                .ok()
                .filter(|s| s.abs() <= SCORE_LIMIT)
                .unwrap_or_else(|| panic!("a score of {s} outside the record's range"))
        })
    };
    GameRecord {
        index,
        seed,
        kind,
        white: u16::try_from(start.white).expect("an array number"),
        black: u16::try_from(start.black).expect("an array number"),
        plies: start.plies.iter().map(|&m| encode_move(m)).collect(),
        moves: played
            .moves
            .iter()
            .map(|&(m, s)| (encode_move(m), label(s)))
            .collect(),
        outcome: match played.outcome {
            Outcome::White => 0,
            Outcome::Black => 1,
            Outcome::Draw => 2,
        },
        ending: match played.ending {
            Ending::Mate => 0,
            Ending::Stalemate => 1,
            Ending::Repetition => 2,
            Ending::FiftyMoves => 3,
            Ending::InsufficientMaterial => 4,
        },
        refused: u16::try_from(refused).unwrap_or(u16::MAX),
    }
}
