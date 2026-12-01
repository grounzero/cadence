// SPDX-License-Identifier: GPL-3.0-or-later

//! The answers are emitted raw and `version.rs` composes the string. Both fall back toward less
//! released: an export names its commit and never its tag, and a tree that names neither is
//! `unknown`.

include!("../build_facts.rs");

/// Cut from the full hash rather than asked of `--short`, whose length grows with the repository,
/// so the string is a function of the commit alone.
const COMMIT_LEN: usize = 7;

fn main() {
    let (full, dirty, root) = build_facts(Path::new(env!("CARGO_MANIFEST_DIR")));
    // The archived binaries are filed under the short commit, so a build and its archive share
    // one searchable string; `unknown` is its own seven letters.
    let commit: String = full.chars().take(COMMIT_LEN).collect();
    // Annotated tags only, and only the one naming this version, so neither a lightweight tag
    // nor another tag on the commit can make a release.
    let describe = [
        "describe",
        "--exact-match",
        "--match",
        env!("CARGO_PKG_VERSION"),
    ];
    let tag = root
        .and_then(|root| git(&root, &describe))
        .unwrap_or_default();

    println!("cargo::rustc-env=CADENCE_COMMIT={commit}");
    println!("cargo::rustc-env=CADENCE_COMMIT_FULL={full}");
    println!("cargo::rustc-env=CADENCE_TAG={tag}");
    println!("cargo::rustc-env=CADENCE_DIRTY={}", u8::from(dirty));
    let target = std::env::var("TARGET").unwrap_or_else(|_| "unknown".to_string());
    println!("cargo::rustc-env=CADENCE_TARGET={target}");
    // The `-C target-feature` flags the build was given, and the whole set they resolve to.
    println!("cargo::rerun-if-env-changed=CARGO_ENCODED_RUSTFLAGS");
    let flags = std::env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_default();
    let features: Vec<&str> = flags
        .split('\x1f')
        .filter_map(|flag| {
            flag.trim_start_matches("-C")
                .strip_prefix("target-feature=")
        })
        .collect();
    println!(
        "cargo::rustc-env=CADENCE_TARGET_FEATURES={}",
        features.join(",")
    );
    let cfg = std::env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default();
    println!("cargo::rustc-env=CADENCE_CFG_FEATURES={cfg}");
}
