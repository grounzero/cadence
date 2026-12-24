// SPDX-License-Identifier: GPL-3.0-or-later

//! A game ends by the rules alone, a game is a function of its seed, and its moves replay to the
//! ending it names. A game's searches share one set of histories, empty at its start.

mod support;

#[path = "datagen/games.rs"]
mod games;

#[path = "datagen/command.rs"]
mod command;

use cadence_dataset::sha256::sha256;
use cadence_engine::datagen;
use cadence_engine::position::shipped_net_in;
use cadence_engine::score;
use cadence_engine::transposition_table::Table;
use cadence_nnue::net::LEELA_MIX;
use cadence_nnue::{LoadError, Network, Provenance};

fn table() -> Table {
    Table::new(datagen::HASH_MB).expect("a datagen table")
}

/// A net naming the ruled outside dataset loads as the net a build ships, for play and the bench,
/// and datagen refuses it by its own check.
#[test]
fn datagen_refuses_the_outside_net_a_build_may_ship() {
    let bytes = Network::seeded(3, Provenance::External(LEELA_MIX.to_string())).to_bytes();
    let shipped = shipped_net_in(&bytes).map(|net| net.is_some());
    assert_eq!(shipped, Ok(true));
    let reason = LoadError::NotSelfPlay(LEELA_MIX.to_string());
    let refused = datagen::net_in(&bytes).map(|net| net.is_some());
    let want = format!("the shipped net may not generate data: {reason}");
    assert_eq!(refused, Err(want));
    let self_play = Network::seeded(3, Provenance::SelfPlay).to_bytes();
    let taken = datagen::net_in(&self_play).map(|net| net.is_some());
    assert_eq!(taken, Ok(true));
    assert_eq!(datagen::net_in(&[]).map(|net| net.is_some()), Ok(false));
}

/// A named net file is taken by datagen's own check with the SHA-256 of its bytes, and a file that
/// does not read or holds a net not trained on self-play is refused naming the file.
#[test]
fn a_named_net_file_is_held_to_datagen_s_check() {
    let dir = support::Scratch::new("named-net");
    let (taken, mix, missing) = (dir.join("a.cdnn"), dir.join("b.cdnn"), dir.join("c.cdnn"));
    let bytes = Network::seeded(3, Provenance::SelfPlay).to_bytes();
    std::fs::write(&taken, &bytes).expect("writes");
    let outside = Provenance::External(LEELA_MIX.to_string());
    std::fs::write(&mix, Network::seeded(3, outside).to_bytes()).expect("writes");
    let played = datagen::played_by(Some(taken.as_path()));
    let played = played.map(|p| (p.net.is_some(), p.sha256));
    let refused = datagen::played_by(Some(mix.as_path())).err();
    let unread = datagen::played_by(Some(missing.as_path())).err();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(played, Ok((true, sha256(&bytes))));
    let reason = LoadError::NotSelfPlay(LEELA_MIX.to_string());
    let want = format!("--net {}: {reason}", mix.display());
    assert_eq!(refused, Some(want));
    let unread = unread.expect("a file that does not read was taken");
    let named = format!("--net {}: ", missing.display());
    assert!(unread.starts_with(&named), "{unread}");
}

/// The converter reads mates by the dataset crate's bound, so it must be the search's.
#[test]
fn the_dataset_mate_bound_is_the_searchs() {
    assert_eq!(
        i32::from(cadence_dataset::constants::MATE_BOUND),
        score::value(cadence_engine::score::MATE_IN_MAX_PLY)
    );
}
