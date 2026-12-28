// SPDX-License-Identifier: GPL-3.0-or-later

//! Decides which files the checks read. Git lists them, or a walk of the directories does where git
//! cannot answer.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The files in `__pycache__` hold absolute paths from the machine that compiled them.
pub(crate) const SKIP_DIRS: &[&str] = &[".git", "target", "__pycache__"];

/// The net's weights are not text, so they would read as stray characters. The engine's loader
/// checks the file instead.
pub(crate) const NET_FILE: &str = "nnue/net.cdnn";

/// A commit is checked from the index, because the working tree may hold a fix that was never
/// staged, or a fault that the commit does not carry.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    WorkingTree,
    Index,
}

pub(crate) fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .map_err(|e| format!("could not run git: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// The bytes must come from `-z`, because git otherwise quotes and escapes non-ASCII paths.
fn nul_separated(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes)
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

pub(crate) fn index_paths(root: &Path) -> Result<Vec<String>, String> {
    Ok(nul_separated(&git(root, &["ls-files", "--cached", "-z"])?))
}

/// Lists only what this commit adds or changes, because continuous integration reads the whole
/// tree.
pub(crate) fn staged_changes(root: &Path) -> Result<Vec<String>, String> {
    if git(root, &["rev-parse", "--verify", "-q", "HEAD"]).is_err() {
        // The first commit has nothing to compare with.
        return index_paths(root);
    }
    let args = [
        "diff",
        "--cached",
        "--name-only",
        "--diff-filter=ACMR",
        "-z",
        "HEAD",
    ];
    Ok(nul_separated(&git(root, &args)?))
}

/// The net is skipped at its exact path only, so a copy anywhere else is read as text and refused.
pub(crate) fn not_source(rel: &str) -> bool {
    rel == NET_FILE
        || rel
            .split('/')
            .any(|p| SKIP_DIRS.contains(&p) || p == ".DS_Store")
}

/// Leaves out the files git ignores, such as an `OpenBench` worker's `worker.json`, because they
/// are not source. Where git cannot answer, a walk leaves out only what `not_source` names, so it
/// reads that file too.
pub(crate) fn working_paths(root: &Path) -> Result<Vec<PathBuf>, String> {
    let args = [
        "ls-files",
        "--cached",
        "--others",
        "--exclude-standard",
        "-z",
    ];
    let Ok(listed) = git(root, &args) else {
        return walked_paths(root);
    };
    Ok(nul_separated(&listed)
        .into_iter()
        .filter(|rel| !not_source(rel))
        .map(|rel| root.join(rel))
        .filter(|path| path.is_file())
        .collect())
}

/// Used where git cannot answer. It leaves out what `not_source` names, as the listing does, but it
/// knows no ignore rules, so it reads ignored files too.
fn walked_paths(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    collect_all(root, &mut paths).map_err(|e| e.to_string())?;
    paths.retain(|path| {
        let rel = path.strip_prefix(root).unwrap_or(path);
        !not_source(&rel.to_string_lossy().replace('\\', "/"))
    });
    Ok(paths)
}

/// In a linked worktree `.git` is a file that holds an absolute path, so it is skipped as a file
/// too.
fn collect_all(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let ty = entry.file_type()?;
        let name = entry.file_name();
        if ty.is_dir() {
            if SKIP_DIRS.iter().any(|s| *s == name) {
                continue;
            }
            collect_all(&path, out)?;
        } else if ty.is_file() && name != ".DS_Store" && name != ".git" {
            out.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn rel_of(root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).expect("a path under the root");
    rel.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::rel_of;
    use crate::tree::{NET_FILE, collect_all, not_source, walked_paths};

    #[test]
    fn the_net_is_skipped_at_its_one_path_and_nowhere_else() {
        assert!(not_source(NET_FILE));
        for rel in [
            "nnue/net.cdnn.old",
            "nnue/nets/net.cdnn",
            "engine/net.cdnn",
            "net.cdnn",
            "nnue/src/net.rs",
        ] {
            assert!(!not_source(rel), "{rel} skipped");
        }
    }

    #[test]
    fn a_worktrees_dot_git_file_is_not_collected() {
        let dir = std::env::temp_dir().join(format!("cadence-xtask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a directory to walk");
        std::fs::write(
            dir.join(".git"),
            // Written in two parts, because this file is checked too and may not hold a home
            // directory's path.
            ["gitdir: /", "Users/someone/git/clone/.git/worktrees/w\n"].concat(),
        )
        .expect("the worktree marker");
        std::fs::write(dir.join("kept.rs"), "// a file the walk keeps\n").expect("a kept file");

        let mut found = Vec::new();
        collect_all(&dir, &mut found).expect("the walk");
        let names: Vec<String> = found
            .iter()
            .filter_map(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .collect();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(
            names.iter().any(|n| n == "kept.rs"),
            "walked nothing: {names:?}"
        );
        assert!(
            !names.iter().any(|n| n == ".git"),
            "a worktree's .git file was collected and the boundary scan would read it: {names:?}"
        );
    }

    #[test]
    fn the_walk_leaves_out_what_is_not_source() {
        let root = std::env::temp_dir().join(format!("xtask-walk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["nnue", "src", "target"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(root.join(NET_FILE), [0xff_u8, 0xfe]).unwrap();
        std::fs::write(root.join("src/kept.rs"), "kept").unwrap();
        std::fs::write(root.join("target/built"), "built").unwrap();
        std::fs::write(root.join(".DS_Store"), "finder").unwrap();
        let mut read: Vec<String> = walked_paths(&root)
            .unwrap()
            .iter()
            .map(|path| rel_of(&root, path))
            .collect();
        read.sort();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(read, ["src/kept.rs"]);
    }
}
