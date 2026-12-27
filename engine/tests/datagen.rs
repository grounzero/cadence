// SPDX-License-Identifier: GPL-3.0-or-later

//! Datagen has the engine play itself to make training data. A game must depend on its seed alone,
//! so that `verify` can play it again and compare.

mod support;

#[path = "datagen/games.rs"]
mod games;

#[path = "datagen/command.rs"]
mod command;

#[cfg(feature = "packed-datagen")]
#[path = "datagen/starts.rs"]
mod starts;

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

/// A build may ship a net trained partly on outside data, but such a net must never generate
/// training data, so datagen has a check of its own.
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

/// The dataset crate keeps its own copy of this bound to recognise mate scores, so the two must be
/// equal.
#[test]
fn the_dataset_mate_bound_is_the_searchs() {
    assert_eq!(
        i32::from(cadence_dataset::constants::MATE_BOUND),
        score::value(cadence_engine::score::MATE_IN_MAX_PLY)
    );
}
