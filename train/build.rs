// SPDX-License-Identifier: GPL-3.0-or-later

//! Stamps the trainer with its commit and whether its tree was modified, because a net's file names
//! the commit that trained it. `cadence-train run` refuses a build that has no commit or a modified
//! tree.

include!("../build_facts.rs");

fn main() {
    let (commit, dirty, _) = build_facts(Path::new(env!("CARGO_MANIFEST_DIR")));
    println!("cargo::rustc-env=CADENCE_TRAIN_COMMIT={commit}");
    println!("cargo::rustc-env=CADENCE_TRAIN_DIRTY={}", u8::from(dirty));
}
