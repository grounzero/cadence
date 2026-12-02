// SPDX-License-Identifier: GPL-3.0-or-later

//! The converter's own commit and whether its tree was modified, which its output manifest names.
//! A tree that names no commit leaves it `unknown`, and the converter built from one refuses to run.

include!("../build_facts.rs");

fn main() {
    let (commit, dirty, _) = build_facts(Path::new(env!("CARGO_MANIFEST_DIR")));
    println!("cargo::rustc-env=CADENCE_TOOLS_COMMIT_FULL={commit}");
    println!("cargo::rustc-env=CADENCE_TOOLS_DIRTY={}", u8::from(dirty));
}
