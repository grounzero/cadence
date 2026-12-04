// SPDX-License-Identifier: GPL-3.0-or-later

//! A diagnostic, not a gate: datagen's own games at its node count with its stand pat, each
//! search's trigger counts summed, with the searches each fired in at least once and ten times.

use cadence_engine::datagen::{self, HASH_MB};
use cadence_engine::search::TRIGGER_NAMES;
use cadence_engine::tt::Table;

fn read(seed: u64, games: u64) {
    let tt = Table::new(HASH_MB).expect("a table");
    let n = TRIGGER_NAMES.len();
    let mut total = vec![0u64; n];
    let mut once = vec![0u64; n];
    let mut tenfold = vec![0u64; n];
    let (mut searches, mut nodes) = (0u64, 0u64);
    for number in 0..games {
        for (searched, counts) in datagen::play_triggers(seed, number, &tt, true) {
            searches += 1;
            nodes += searched;
            for (k, &c) in counts.iter().enumerate() {
                total[k] += c;
                once[k] += u64::from(c > 0);
                tenfold[k] += u64::from(c >= 10);
            }
        }
    }
    println!("TOTAL seed {seed} games {games} searches {searches} nodes {nodes}");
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
