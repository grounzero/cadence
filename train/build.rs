// SPDX-License-Identifier: GPL-3.0-or-later

//! The recipe's own commit and whether its tree was modified: a net names the commit that trained
//! it, so a run refuses a tree that names none.

include!("../build_facts.rs");

fn main() {
    let (commit, dirty, _) = build_facts(Path::new(env!("CARGO_MANIFEST_DIR")));
    println!("cargo::rustc-env=CADENCE_TRAIN_COMMIT={commit}");
    println!("cargo::rustc-env=CADENCE_TRAIN_DIRTY={}", u8::from(dirty));
}
