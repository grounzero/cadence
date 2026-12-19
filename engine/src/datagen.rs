// SPDX-License-Identifier: GPL-3.0-or-later

//! Every game is seeded by its number, so a run's file is the same whatever the thread count and
//! whichever thread finished first.

mod command;
pub mod game;
pub mod opening;
#[cfg(feature = "packed-datagen")]
pub mod packed;
#[cfg(any(test, feature = "packed-datagen"))]
mod pool;
#[cfg(any(test, feature = "packed-datagen"))]
mod staged;
#[cfg(feature = "packed-datagen")]
pub mod values;
#[cfg(feature = "packed-datagen")]
pub mod verify;
mod walk;

use cadence_core::rng::splitmix64;
use cadence_nnue::AnyNetwork;

use crate::score;

#[cfg(feature = "packed-datagen")]
use command::Failure;
pub use command::{WITHOUT_PACKED, run};
#[cfg(feature = "packed-datagen")]
pub(crate) use command::{number, split};
#[cfg(feature = "packed-datagen")]
pub(crate) use pool::panic_text;
#[cfg(feature = "packed-datagen")]
pub use pool::spawn_search;

/// Compiled in, like `bench`'s depth, so a chunk's header names every setting that shaped it.
pub const NODES: u64 = cadence_dataset::constants::NODES;

// The dataset's filter drops a mate and a table's result by its own bounds, and a record holds
// scores up to its own limit, so each is held here to the search's scale, in every build.
const _: () =
    assert!(score::value(score::MATE_IN_MAX_PLY) == cadence_dataset::constants::MATE_BOUND as i32);
const _: () = assert!(
    score::value(score::TB_WIN_IN_MAX_PLY) == cadence_dataset::constants::DECIDED_BOUND as i32
);
const _: () = assert!(score::value(score::MATE) <= cadence_dataset::chunk::SCORE_LIMIT as i32);

/// Cleared at the start of every game.
pub const HASH_MB: usize = cadence_dataset::constants::HASH_MB;

/// The most workers a run starts.
pub const MAX_THREADS: usize = 256;

/// The most games past the next one to be written that a worker may start, which bounds the records
/// held for reordering; four times `MAX_THREADS`, so a run nothing delays never waits on it.
pub const AHEAD: u64 = 1_024;

/// The net in `bytes` as datagen takes one, by its own check and not the shipped net's: `None` for
/// no bytes, else a self-play net.
///
/// # Errors
///
/// A net the datagen loader refuses, a canary's or an outside dataset's, with its reason.
pub fn net_in(bytes: &[u8]) -> Result<Option<AnyNetwork>, String> {
    (!bytes.is_empty())
        .then(|| AnyNetwork::for_datagen(bytes))
        .transpose()
        .map_err(|e| format!("the shipped net may not generate data: {e}"))
}

/// Hashed twice, so runs with different seeds share a game only by a 64-bit coincidence.
#[must_use]
pub fn game_seed(seed: u64, number: u64) -> u64 {
    splitmix64(splitmix64(seed).0 ^ number).0
}

#[cfg(test)]
mod tests {

    use super::game_seed;

    /// A change to the derivation changes every dataset, so it fails here first.
    #[test]
    fn a_game_seed_is_pinned_to_its_derivation() {
        assert_eq!(game_seed(0, 0), 0xA706_DD2F_4D19_7E6F);
        assert_eq!(game_seed(5, 3), 0x67E0_7EA6_E630_C1F5);
    }
}
