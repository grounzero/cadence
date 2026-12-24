// SPDX-License-Identifier: GPL-3.0-or-later

//! Composes the version the engine reports from what `build.rs` found. It is done here because a
//! build script cannot be tested.

/// Empty unless the commit built has an annotated tag naming this version.
const TAG: &str = env!("CADENCE_TAG");

const PACKAGE: &str = env!("CARGO_PKG_VERSION");

/// The first seven digits of the commit built, or `unknown`.
pub const COMMIT: &str = env!("CADENCE_COMMIT");

/// All forty digits of the commit built, or `unknown`.
pub const COMMIT_FULL: &str = env!("CADENCE_COMMIT_FULL");

/// `1` when a tracked file differed from the commit, staged or not, and `0` otherwise.
const DIRTY: &str = env!("CADENCE_DIRTY");

pub const MODIFIED: bool = DIRTY.len() == 1 && DIRTY.as_bytes()[0] == b'1';

/// The target triple, such as `x86_64-unknown-linux-gnu`.
pub const TARGET: &str = env!("CADENCE_TARGET");

/// The `-C target-feature` flags the build was given, separated by commas.
pub const TARGET_FEATURES: &str = env!("CADENCE_TARGET_FEATURES");

/// Every processor feature the build may use, as `cfg(target_feature)` lists them: the target's own
/// as well as those the flags add.
pub const CFG_FEATURES: &str = env!("CADENCE_CFG_FEATURES");

/// The version in the UCI `id name`. It is the bare release number only when the commit is tagged
/// with that number and no file was changed.
pub const VERSION: &str = if is_release(TAG, PACKAGE) && !MODIFIED {
    PACKAGE
} else if MODIFIED {
    concat!(
        env!("CARGO_PKG_VERSION"),
        "-dev-",
        env!("CADENCE_COMMIT"),
        "-dirty"
    )
} else {
    concat!(env!("CARGO_PKG_VERSION"), "-dev-", env!("CADENCE_COMMIT"))
};

/// Composes the string as [`VERSION`] does, so that a test can try every form: a constant has only
/// the one this build gives it.
#[must_use]
pub fn version_of(package: &str, tag: &str, commit: &str, modified: bool) -> String {
    if is_release(tag, package) && !modified {
        return package.to_string();
    }
    let dirty = if modified { "-dirty" } else { "" };
    format!("{package}-dev-{commit}{dirty}")
}

/// The two must be equal and not only start alike, because a tag such as `0.3.0-rc1` is not the
/// release `0.3.0`.
const fn is_release(tag: &str, package: &str) -> bool {
    let (tag, package) = (tag.as_bytes(), package.as_bytes());
    if tag.is_empty() || tag.len() != package.len() {
        return false;
    }
    let mut i = 0;
    while i < tag.len() {
        if tag[i] != package[i] {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{
        COMMIT, COMMIT_FULL, DIRTY, MODIFIED, PACKAGE, TAG, TARGET, VERSION, is_release, version_of,
    };

    #[test]
    fn the_version_takes_four_shapes() {
        assert_eq!(version_of("0.6.0", "0.6.0", "abc1234", false), "0.6.0");
        assert_eq!(
            version_of("0.6.0", "", "abc1234", false),
            "0.6.0-dev-abc1234"
        );
        assert_eq!(
            version_of("0.6.0", "0.6.0", "abc1234", true),
            "0.6.0-dev-abc1234-dirty"
        );
        assert_eq!(
            version_of("0.6.0", "", "abc1234", true),
            "0.6.0-dev-abc1234-dirty"
        );
        assert_eq!(
            version_of("0.6.0", "", "unknown", false),
            "0.6.0-dev-unknown"
        );
        assert_eq!(VERSION, version_of(PACKAGE, TAG, COMMIT, MODIFIED));
    }

    /// A dataset names the commit that made it by the full hash.
    #[test]
    fn the_full_commit_is_forty_hex_digits_or_unknown() {
        if COMMIT_FULL == "unknown" {
            assert_eq!(COMMIT, "unknown");
        } else {
            assert_eq!(COMMIT_FULL.len(), 40, "{COMMIT_FULL}");
            assert!(
                COMMIT_FULL.bytes().all(|b| b.is_ascii_hexdigit()),
                "{COMMIT_FULL}"
            );
            assert_eq!(COMMIT, &COMMIT_FULL[..7]);
        }
    }

    #[test]
    fn the_modified_flag_is_zero_or_one_and_the_target_a_triple() {
        assert!(DIRTY == "0" || DIRTY == "1", "`{DIRTY}`");
        assert!(TARGET.split('-').count() >= 3, "`{TARGET}`");
    }

    /// The empty tag matters most, because `build.rs` gives an empty one whenever it cannot read a
    /// tag.
    #[test]
    fn only_an_exact_tag_releases() {
        assert!(is_release("0.3.0", "0.3.0"));
        for tag in [
            "",
            "0.3",
            "0.3.0-rc1",
            "v0.3.0",
            "0.3.1",
            "0.30.0",
            " 0.3.0",
            "0.3.0-dirty",
        ] {
            assert!(
                !is_release(tag, "0.3.0"),
                "`{tag}` must not read as a release"
            );
        }
    }

    #[test]
    fn the_version_string_is_one_of_three_shapes() {
        assert!(
            VERSION.starts_with(PACKAGE),
            "{VERSION} does not open with {PACKAGE}"
        );
        let suffix = &VERSION[PACKAGE.len()..];
        assert!(
            suffix.is_empty()
                || suffix == format!("-dev-{COMMIT}")
                || suffix == format!("-dev-{COMMIT}-dirty"),
            "{VERSION} is neither the bare version nor a dev build of it"
        );
    }

    /// Otherwise the version could end in a bare `-dev-`, which looks cut off, or could name one
    /// commit at different lengths.
    #[test]
    fn the_commit_is_always_something_of_one_length() {
        assert_ne!(COMMIT, "");
        assert!(
            COMMIT == "unknown"
                || (COMMIT.len() == 7 && COMMIT.bytes().all(|b| b.is_ascii_hexdigit())),
            "{COMMIT}"
        );
    }
}
