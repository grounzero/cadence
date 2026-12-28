// SPDX-License-Identifier: GPL-3.0-or-later

//! Passes the commit, the tag and the build flags to `version.rs`, which composes the version
//! string. When git cannot answer, the build must never look more released than it is: exported
//! source names its commit but no tag, and source with no commit to name is `unknown`.

include!("../build_facts.rs");

/// The full hash is cut to this length here, because `git rev-parse --short` gives more digits as
/// the repository grows and one commit would then have several names.
const COMMIT_LEN: usize = 7;

fn main() {
    let (full, dirty, root) = build_facts(Path::new(env!("CARGO_MANIFEST_DIR")));
    // Archived binaries are filed under the same short commit, so a search for it finds both the
    // build and its archive. `unknown` is seven letters, so the cut leaves it whole.
    let commit: String = full.chars().take(COMMIT_LEN).collect();
    // Without `--tags`, `git describe` reads only annotated tags, and `--match` allows only the one
    // naming this version, so no other tag on the commit can make this build a release.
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
    // Cargo separates the flags with the byte 0x1f. `-C` may be joined to the flag that follows it
    // or be a flag of its own, and both forms are read.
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
