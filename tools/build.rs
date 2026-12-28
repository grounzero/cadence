// SPDX-License-Identifier: GPL-3.0-or-later

//! Stamps the converter with its commit and whether its tree was modified, which each conversion's
//! manifest records. A converter that does not know its commit refuses to run.

include!("../build_facts.rs");

fn main() {
    let (commit, dirty, _) = build_facts(Path::new(env!("CARGO_MANIFEST_DIR")));
    println!("cargo::rustc-env=CADENCE_TOOLS_COMMIT_FULL={commit}");
    println!("cargo::rustc-env=CADENCE_TOOLS_DIRTY={}", u8::from(dirty));
}
