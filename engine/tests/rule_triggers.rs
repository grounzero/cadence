// SPDX-License-Identifier: GPL-3.0-or-later

//! A diagnostic, not a gate: the packed writer's games with the shipped net, at datagen's node
//! count and stand pat, each search's counts summed with the searches each fired in once and ten
//! times.
#![cfg(feature = "packed-datagen")]

use cadence_engine::datagen::HASH_MB;
use cadence_engine::datagen::packed::{self, chunk_seed};
use cadence_engine::search::TRIGGER_NAMES;
use cadence_engine::tt::Table;

/// Net 4's runs and net 5's control: half standard starts and half Chess960.
const SHARE: u8 = 50;

fn read(seed: u64, games: u64) {
    let tt = Table::new(HASH_MB).expect("a table");
    let net = packed::shipped_net()
        .expect("a net the build may generate with")
        .expect("a shipped net, since datagen's searches are a net's");
    let head = packed::shipped_net_sha256()[..4]
        .try_into()
        .map(u32::from_be_bytes)
        .expect("four bytes");
    let n = TRIGGER_NAMES.len();
    let mut total = vec![0u64; n];
    let mut once = vec![0u64; n];
    let mut tenfold = vec![0u64; n];
    let (mut searches, mut nodes) = (0u64, 0u64);
    for number in 0..games {
        let index = u32::try_from(number).expect("a game index");
        let played =
            packed::play_triggers(chunk_seed(seed, 0), index, SHARE, true, &tt, Some(&net));
        for (searched, counts) in played {
            searches += 1;
            nodes += searched;
            for (k, &c) in counts.iter().enumerate() {
                total[k] += c;
                once[k] += u64::from(c > 0);
                tenfold[k] += u64::from(c >= 10);
            }
        }
    }
    println!("TOTAL seed {seed} games {games} searches {searches} nodes {nodes} net {head:08x}");
    for (((name, t), o), ten) in TRIGGER_NAMES.iter().zip(&total).zip(&once).zip(&tenfold) {
        println!("ROW {name} {t} {o} {ten}");
    }
}

fn on_big_stack(work: impl FnOnce() + Send) {
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn_scoped(s, work)
            .expect("a thread")
            .join()
            .expect("the reading");
    });
}

#[test]
#[ignore = "a diagnostic"]
fn rule_triggers() {
    let seed: u64 = std::env::var("SEED").map_or(1, |s| s.parse().expect("a seed"));
    let games: u64 = std::env::var("GAMES").map_or(10, |s| s.parse().expect("a count"));
    on_big_stack(|| read(seed, games));
}
