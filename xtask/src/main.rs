// SPDX-License-Identifier: GPL-3.0-or-later

//! Repository chores, run as `cargo xtask <subcommand>`; not a workspace member.

#![forbid(unsafe_code)]

mod boundary;
mod changelog;
mod headers;
mod hooks;
mod nps;
mod rules;
mod tree;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::boundary::{BOUNDARY_NOT_EXAMINED, STAGED_NOT_EXAMINED, check_boundary};
use crate::changelog::{CHANGELOG_NOT_EXAMINED, check_changelog};
use crate::headers::{HEADERS_NOT_EXAMINED, check_headers};
use crate::hooks::install_hooks;
use crate::nps::nps;
use crate::tree::Source;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("check-headers") => stating(check_headers(), HEADERS_NOT_EXAMINED),
        Some("check-boundary") => {
            let rest: Vec<String> = args.collect();
            match rest
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .as_slice()
            {
                [] => stating(check_boundary(Source::WorkingTree), BOUNDARY_NOT_EXAMINED),
                ["--staged"] => stating(
                    stating(check_boundary(Source::Index), BOUNDARY_NOT_EXAMINED),
                    &[STAGED_NOT_EXAMINED],
                ),
                _ => {
                    eprintln!("xtask check-boundary: expected no argument or `--staged`");
                    ExitCode::FAILURE
                }
            }
        }
        Some("check-changelog") => stating(check_changelog(), CHANGELOG_NOT_EXAMINED),
        Some("install-hooks") => install_hooks(),
        Some("nps") => nps(&args.collect::<Vec<_>>()),
        Some(other) => {
            eprintln!("xtask: unknown subcommand `{other}`");
            usage();
            ExitCode::FAILURE
        }
        None => {
            usage();
            ExitCode::FAILURE
        }
    }
}

/// A pass saying only "OK" reads like one that looked at everything, so each check names what
/// it did not.
fn stating(code: ExitCode, spots: &[&str]) -> ExitCode {
    for spot in spots {
        println!("  not examined: {spot}");
    }
    code
}

fn usage() {
    eprintln!("usage: cargo xtask <subcommand>");
    eprintln!();
    eprintln!("subcommands:");
    eprintln!("  check-headers   verify every .rs file carries the GPL notice");
    eprintln!("  check-boundary  verify references resolve here, and punctuation and vocabulary");
    eprintln!("                  --staged: read the index rather than the working tree");
    eprintln!("  check-changelog verify every release tag has a CHANGELOG.md entry");
    eprintln!("  install-hooks   point git at .githooks/ for this clone");
    eprintln!("  nps             measure the bench's speed the way the SPRT harness measures it");
    eprintln!();
    eprintln!(
        "usage: cargo xtask nps [--binary PATH] [--concurrency N] [--pairs N] [--reference N]"
    );
}

/// The tree this run stands in, never the one the checker was built in: a built checker copied
/// into another worktree would otherwise read the tree it came from.
fn repo_root() -> PathBuf {
    let here = std::env::current_dir().expect("a current directory");
    tree_above(&here).unwrap_or_else(|| {
        eprintln!(
            "xtask: DID NOT RUN: {} is in no tree holding {MANIFEST}",
            here.display()
        );
        std::process::exit(2);
    })
}

/// This crate's manifest, which marks a tree's root whether or not git can be asked.
const MANIFEST: &str = "xtask/Cargo.toml";

/// The nearest directory, from `start` up, that holds [`MANIFEST`].
fn tree_above(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|dir| dir.join(MANIFEST).is_file())
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::boundary::{BOUNDARY_NOT_EXAMINED, STAGED_NOT_EXAMINED};
    use crate::changelog::CHANGELOG_NOT_EXAMINED;
    use crate::headers::HEADERS_NOT_EXAMINED;
    use crate::{MANIFEST, repo_root, tree_above};

    #[test]
    fn every_check_names_what_it_did_not_examine() {
        let lists: [&[&str]; 4] = [
            HEADERS_NOT_EXAMINED,
            BOUNDARY_NOT_EXAMINED,
            &[STAGED_NOT_EXAMINED],
            CHANGELOG_NOT_EXAMINED,
        ];
        for spots in lists {
            assert!(!spots.is_empty(), "a check with nothing listed");
            for spot in spots {
                assert!(
                    !spot.trim().is_empty() && spot.is_ascii(),
                    "an empty or non-ASCII spot: {spot:?}"
                );
            }
        }
    }

    /// A scratch tree: the root is found from any directory inside it and from none outside it.
    #[test]
    fn the_root_is_the_tree_a_run_stands_in() {
        let base = std::env::temp_dir().join(format!("xtask-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let tree = base.join("tree");
        std::fs::create_dir_all(tree.join("xtask")).unwrap();
        std::fs::create_dir_all(tree.join("engine/src")).unwrap();
        std::fs::write(tree.join(MANIFEST), "").unwrap();
        let found = [
            tree_above(&tree),
            tree_above(&tree.join("xtask")),
            tree_above(&tree.join("engine/src")),
        ];
        let outside = tree_above(&base);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(found, [Some(tree.clone()), Some(tree.clone()), Some(tree)]);
        assert_eq!(outside, None, "a directory above the tree");
    }

    /// Cargo runs these tests from the crate's own directory, so a run in place reads the tree
    /// it was built in.
    #[test]
    fn a_run_in_place_reads_the_tree_it_was_built_in() {
        let built = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("the crate sits in the tree");
        assert_eq!(
            std::fs::canonicalize(repo_root()).unwrap(),
            std::fs::canonicalize(built).unwrap()
        );
    }
}
