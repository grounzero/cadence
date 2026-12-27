// SPDX-License-Identifier: GPL-3.0-or-later

//! Makes training games. Every random choice in a game comes from the run's seed and the game's
//! number, so the games are the same however many threads play them and whichever finishes first.

mod command;
pub mod game;
#[cfg(feature = "packed-datagen")]
pub mod lines;
#[cfg(feature = "packed-datagen")]
pub mod packed;
#[cfg(any(test, feature = "packed-datagen"))]
mod pool;
#[cfg(any(test, feature = "packed-datagen"))]
mod staged;
#[cfg(feature = "packed-datagen")]
pub mod starts;
#[cfg(feature = "packed-datagen")]
pub mod values;
#[cfg(feature = "packed-datagen")]
pub mod verify;
mod walk;

use std::fs;
use std::path::Path;

use cadence_core::random::splitmix64;
use cadence_dataset::sha256::sha256;
use cadence_nnue::AnyNetwork;
use cadence_nnue::net::EMBEDDED;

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

/// Nodes searched for each move. It is compiled in and not a flag, so that what a chunk's header
/// names is everything that shaped its games.
pub const NODES: u64 = cadence_dataset::constants::NODES;

// The dataset crate keeps its own copies of these score bounds, and every build checks them against
// the engine's. The first two must be equal, and the most a record can hold must be no less than a
// mate.
const _: () =
    assert!(score::value(score::MATE_IN_MAX_PLY) == cadence_dataset::constants::MATE_BOUND as i32);
const _: () = assert!(
    score::value(score::TB_WIN_IN_MAX_PLY) == cadence_dataset::constants::DECIDED_BOUND as i32
);
const _: () = assert!(score::value(score::MATE) <= cadence_dataset::chunk::SCORE_LIMIT as i32);

/// The table is cleared at the start of every game, so that no game depends on an earlier one.
pub const HASH_MB: usize = cadence_dataset::constants::HASH_MB;

pub const MAX_THREADS: usize = 256;

/// How many games may be started and not yet written, which limits how many finished games wait in
/// memory for their turn. It is four times `MAX_THREADS`, so that one long game does not soon make
/// the other workers wait.
pub const AHEAD: u64 = 1_024;

/// `None` if `bytes` is empty. The check is data generation's own and not the shipped net's,
/// because a net may be fit to ship and still not be allowed to generate data.
///
/// # Errors
///
/// A net the datagen loader refuses, with its reason.
pub fn net_in(bytes: &[u8]) -> Result<Option<AnyNetwork>, String> {
    (!bytes.is_empty())
        .then(|| AnyNetwork::for_datagen(bytes))
        .transpose()
        .map_err(|e| format!("the shipped net may not generate data: {e}"))
}

/// The net that plays a run's games, `None` for the handcrafted evaluation, and the SHA-256 of its
/// file as a chunk's header records it, all zeros for none.
#[derive(Clone)]
pub struct Played {
    pub net: Option<AnyNetwork>,
    pub sha256: [u8; 32],
}

impl Played {
    #[must_use]
    pub const fn handcrafted() -> Played {
        Played {
            net: None,
            sha256: [0; 32],
        }
    }
}

/// With no path this is the net the build ships. Either way it is loaded as [`net_in`] loads one,
/// so a net not trained on self-play is refused.
///
/// # Errors
///
/// A file that does not read, or a net the datagen loader refuses, naming the file and its reason.
pub fn played_by(path: Option<&Path>) -> Result<Played, String> {
    let Some(path) = path else {
        let net = net_in(EMBEDDED)?;
        let digest = if net.is_some() {
            sha256(EMBEDDED)
        } else {
            [0; 32]
        };
        return Ok(Played {
            net,
            sha256: digest,
        });
    };
    let named = |e: String| format!("--net {}: {e}", path.display());
    let bytes = fs::read(path).map_err(|e| named(e.to_string()))?;
    let net = AnyNetwork::for_datagen(&bytes).map_err(|e| named(e.to_string()))?;
    Ok(Played {
        net: Some(net),
        sha256: sha256(&bytes),
    })
}

/// The run's seed is hashed before the number is mixed in, so that runs with different seeds share
/// a game only by a 64-bit coincidence. With one hash, game 2 of seed 1 would be game 1 of seed 2.
#[must_use]
pub fn game_seed(seed: u64, number: u64) -> u64 {
    splitmix64(splitmix64(seed).0 ^ number).0
}

#[cfg(test)]
mod tests {

    use super::game_seed;

    /// A change to how a seed is made would change every game of every run, so it must fail here
    /// first.
    #[test]
    fn a_game_seed_is_pinned_to_its_derivation() {
        assert_eq!(game_seed(0, 0), 0xA706_DD2F_4D19_7E6F);
        assert_eq!(game_seed(5, 3), 0x67E0_7EA6_E630_C1F5);
    }
}
