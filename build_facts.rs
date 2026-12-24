// SPDX-License-Identifier: GPL-3.0-or-later

// Every crate's build script includes this file, so the engine, the converter and the trainer name
// the commit they were built from in the same way. It is not a crate, because a build script can
// only use a crate that Cargo has built first.

use std::path::{Path, PathBuf};
use std::process::Command;

/// In a checkout this file holds a placeholder, and `git archive` replaces it with the commit it
/// exports. That is how a build from an export still knows its commit.
const EXPORT_COMMIT: &str = "export-commit";

/// Returns the commit built, in full or as `unknown`, whether a tracked file differed from it, and
/// the repository's root. An export has no git to ask, so it reports no changes and no root.
fn build_facts(manifest_dir: &Path) -> (String, bool, Option<PathBuf>) {
    // Printing any `rerun-if-changed` line turns off Cargo's default of rerunning on every change
    // in the package, so each input must be named.
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=../build_facts.rs");
    let unknown = || ("unknown".to_string(), false, None);
    let Some(tree) = manifest_dir.parent() else {
        return unknown();
    };
    println!(
        "cargo::rerun-if-changed={}",
        tree.join(EXPORT_COMMIT).display()
    );
    let Some(root) = repo_root(tree) else {
        return exported_commit(tree).map_or_else(unknown, |commit| (commit, false, None));
    };
    watch_refs(&root);
    watch_tree(&root);
    let Some(commit) = git(&root, &["rev-parse", "HEAD"]) else {
        return unknown();
    };
    // Only tracked files count, staged or not, as `git describe --dirty` counts them. If git cannot
    // answer, the tree counts as modified.
    let dirty = git_status(&root, &["diff", "--quiet", "HEAD", "--"]) != Some(0);
    (commit, dirty, Some(root))
}

/// Anything but forty lower-case hex digits is refused, so the placeholder in a checkout is never
/// taken for a commit.
fn exported_commit(tree: &Path) -> Option<String> {
    let text = std::fs::read_to_string(tree.join(EXPORT_COMMIT)).ok()?;
    let commit = text.trim();
    let hex = commit
        .bytes()
        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    (commit.len() == 40 && hex).then(|| commit.to_string())
}

/// Git searches upward for a repository, so a tree extracted inside an unrelated one would be
/// stamped with the wrong commit, which is worse than `unknown`. The root git finds must therefore
/// be this tree.
fn repo_root(tree: &Path) -> Option<PathBuf> {
    if !tree.join(".git").exists() {
        return None;
    }
    let toplevel = git(tree, &["rev-parse", "--show-toplevel"])?;
    let toplevel = std::fs::canonicalize(toplevel).ok()?;
    (toplevel == std::fs::canonicalize(tree).ok()?).then(|| tree.to_path_buf())
}

/// In a linked worktree `.git` is a file, so `HEAD` is found through `--git-dir` and the shared
/// refs through `--git-common-dir`. A path is named only if it exists, because a missing one makes
/// Cargo rerun the script on every build.
fn watch_refs(root: &Path) {
    let own = git(root, &["rev-parse", "--git-dir"]);
    let common = git(root, &["rev-parse", "--git-common-dir"]);
    for (dir, name) in [
        (&own, "HEAD"),
        (&common, "refs"),
        (&common, "packed-refs"),
        (&common, "reftable"),
    ] {
        let Some(dir) = dir else { continue };
        // Git may answer with a relative path or an absolute one, and `join` handles both, because
        // joining an absolute path replaces the root.
        let path = root.join(dir).join(name);
        if path.exists() {
            println!("cargo::rerun-if-changed={}", path.display());
        }
    }
}

/// An edit to any tracked file can change whether the tree counts as modified, so every top-level
/// entry is watched.
fn watch_tree(root: &Path) {
    let Some(names) = git(root, &["ls-tree", "--name-only", "HEAD"]) else {
        return;
    };
    for name in names.lines() {
        println!("cargo::rerun-if-changed={}", root.join(name).display());
    }
}

fn git_status(root: &Path, args: &[&str]) -> Option<i32> {
    Command::new("git")
        .current_dir(root)
        .args(args)
        .status()
        .ok()?
        .code()
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!text.is_empty()).then_some(text)
}
