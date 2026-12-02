// SPDX-License-Identifier: GPL-3.0-or-later

// Included by each crate's build script, so the engine, the converter and the trainer name the
// commit they were built from in one way. A build script cannot share a crate without a build.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Holds a placeholder in a checkout, which `git archive` replaces with the commit it exports.
const EXPORT_COMMIT: &str = "export-commit";

/// The commit built, in full or `unknown`; whether a tracked file differed from it; and the
/// repository's root where git answered. An export names its commit and cannot know its changes.
fn build_facts(manifest_dir: &Path) -> (String, bool, Option<PathBuf>) {
    // Emitting anything turns off the default rerun heuristic, so each input is named.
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
    // Tracked files only, staged or not, as `describe --dirty` reads them; an answer git could
    // not give counts as modified.
    let dirty = git_status(&root, &["diff", "--quiet", "HEAD", "--"]) != Some(0);
    (commit, dirty, Some(root))
}

/// Forty lower-case hex digits and nothing else, so the placeholder a checkout holds, or a copy
/// of one, names no commit.
fn exported_commit(tree: &Path) -> Option<String> {
    let text = std::fs::read_to_string(tree.join(EXPORT_COMMIT)).ok()?;
    let commit = text.trim();
    let hex = commit
        .bytes()
        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    (commit.len() == 40 && hex).then(|| commit.to_string())
}

/// Checked against the tree: git searches upward, and a tree extracted inside an unrelated
/// repository would be stamped with a wrong hash, which is worse than `unknown`.
fn repo_root(tree: &Path) -> Option<PathBuf> {
    if !tree.join(".git").exists() {
        return None;
    }
    let toplevel = git(tree, &["rev-parse", "--show-toplevel"])?;
    let toplevel = std::fs::canonicalize(toplevel).ok()?;
    (toplevel == std::fs::canonicalize(tree).ok()?).then(|| tree.to_path_buf())
}

/// A linked worktree's `.git` is a file, so HEAD is resolved through `--git-dir` and the shared
/// refs through `--git-common-dir`. Each path is named only if it exists, because a missing one
/// reruns the script on every build.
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
        // Either answer may be relative to the root, and joining an absolute one replaces it.
        let path = root.join(dir).join(name);
        if path.exists() {
            println!("cargo::rerun-if-changed={}", path.display());
        }
    }
}

/// An edit to any tracked path can change whether the tree is modified, so each top-level one
/// reruns the script.
fn watch_tree(root: &Path) {
    let Some(names) = git(root, &["ls-tree", "--name-only", "HEAD"]) else {
        return;
    };
    for name in names.lines() {
        println!("cargo::rerun-if-changed={}", root.join(name).display());
    }
}

/// The exit status alone, `None` if git could not be run.
fn git_status(root: &Path, args: &[&str]) -> Option<i32> {
    Command::new("git")
        .current_dir(root)
        .args(args)
        .status()
        .ok()?
        .code()
}

/// `None` if git is missing, failed or answered empty: all one thing to the caller.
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
