// SPDX-License-Identifier: GPL-3.0-or-later

//! A game ends by the rules alone, a game is a function of its seed, and its moves replay to the
//! ending it names. A game's searches share one set of histories, empty at its start.

mod support;

#[path = "datagen/games.rs"]
mod games;

#[path = "datagen/command.rs"]
mod command;

use cadence_engine::datagen;
use cadence_engine::tt::Table;

fn table() -> Table {
    Table::new(datagen::HASH_MB).expect("a datagen table")
}

/// The converter reads mates by the dataset crate's bound, so it must be the search's.
#[test]
fn the_dataset_mate_bound_is_the_searchs() {
    assert_eq!(
        i32::from(cadence_dataset::constants::MATE_BOUND),
        cadence_engine::score::MATE_IN_MAX_PLY
    );
}
