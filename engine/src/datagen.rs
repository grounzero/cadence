// SPDX-License-Identifier: GPL-3.0-or-later

//! Every game is seeded by its number, so a run's file is the same whatever the thread count and
//! whichever thread finished first.

mod command;
pub mod extract;
pub mod game;
pub mod opening;
#[cfg(feature = "packed-datagen")]
pub mod packed;
mod pool;
pub mod record;
mod staged;
#[cfg(feature = "packed-datagen")]
pub mod values;
#[cfg(feature = "packed-datagen")]
pub mod verify;
mod walk;

use cadence_core::rng::{Rng, splitmix64};

use crate::score::{self, Score};
use crate::tt::Table;
use crate::version::VERSION;
use record::Record;

#[cfg(feature = "packed-datagen")]
use command::Failure;
pub use command::{WITHOUT_PACKED, run};
#[cfg(feature = "packed-datagen")]
pub(crate) use command::{number, split};
#[cfg(feature = "packed-datagen")]
pub(crate) use pool::panic_text;
pub use pool::{generate, spawn_search};

/// Compiled in, like `bench`'s depth, so a record's provenance line names every setting that shaped
/// it.
pub const NODES: u64 = cadence_dataset::constants::NODES;

// The dataset's filter drops a mate by its own bound and a record holds scores up to its own limit,
// so each is held here to the search's scale, in every build.
const _: () = assert!(score::MATE_IN_MAX_PLY == cadence_dataset::constants::MATE_BOUND as Score);
const _: () = assert!(score::MATE <= cadence_dataset::chunk::SCORE_LIMIT as Score);

/// Cleared at the start of every game.
pub const HASH_MB: usize = cadence_dataset::constants::HASH_MB;

pub const HOLDOUT_EVERY: u64 = 10;

/// The most workers a run starts.
pub const MAX_THREADS: usize = 256;

/// The most games past the next one to be written that a worker may start, which bounds the records
/// held for reordering; four times `MAX_THREADS`, so a run nothing delays never waits on it.
pub const AHEAD: u64 = 1_024;

/// Hashed twice, so runs with different seeds share a game only by a 64-bit coincidence.
#[must_use]
pub fn game_seed(seed: u64, number: u64) -> u64 {
    splitmix64(splitmix64(seed).0 ^ number).0
}

/// A function of `seed` and `number` alone, whatever `tt` held before.
#[must_use]
pub fn play(seed: u64, number: u64, tt: &Table) -> Record {
    let mut rng = Rng::new(game_seed(seed, number));
    let (mut opening, refused) = opening::next(&mut rng, tt);
    let played = game::play(&mut opening.board, NODES, tt);
    Record::new(number, &opening, played, refused)
}

/// Everything that shaped the games.
#[must_use]
pub fn provenance(seed: u64, games: u64) -> String {
    format!(
        "# cadence datagen {VERSION} self-play seed {seed} games {games} nodes {NODES} \
         hash {HASH_MB} plies {} window {} screen {}",
        opening::RANDOM_PLIES,
        opening::WINDOW,
        opening::SCREEN_NODES
    )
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
