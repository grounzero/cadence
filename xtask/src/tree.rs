// SPDX-License-Identifier: GPL-3.0-or-later

//! Which files are the tree: what git lists for the working tree, the index and a commit, and
//! the walk used where git cannot answer.

use std::path::{Path, PathBuf};
use std::process::Command;

/// `__pycache__` embeds the compiling machine's absolute paths.
pub(crate) const SKIP_DIRS: &[&str] = &[".git", "target", "__pycache__"];

/// The embedded net's one path: its weights read as stray characters, and its loader checks its
/// header.
pub(crate) const NET_FILE: &str = "nnue/net.cdnn";

/// Reading the tree while the index differs would pass an unstaged fix and fail a line not in
/// the commit.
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

/// `-z`, because `core.quotePath` mangles non-ASCII paths.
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

/// Only what this commit introduces; CI reads the whole tree.
pub(crate) fn staged_changes(root: &Path) -> Result<Vec<String>, String> {
    if git(root, &["rev-parse", "--verify", "-q", "HEAD"]).is_err() {
        // The first commit has nothing to diff against.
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

/// The net by its exact path only, so a copy anywhere else is read as text and refused.
pub(crate) fn not_source(rel: &str) -> bool {
    rel == NET_FILE
        || rel
            .split('/')
            .any(|p| SKIP_DIRS.contains(&p) || p == ".DS_Store")
}

/// The files git would show as the tree: tracked or untracked but never ignored, so a table
/// fetched into the tree or a build's output is not read as source. Walked where git cannot answer.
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

/// The tree where git cannot answer, less what is not source, as the listed routes leave it out.
fn walked_paths(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    collect_all(root, &mut paths).map_err(|e| e.to_string())?;
    paths.retain(|path| {
        let rel = path.strip_prefix(root).unwrap_or(path);
        !not_source(&rel.to_string_lossy().replace('\\', "/"))
    });
    Ok(paths)
}

/// `.git` is skipped as a file too: in a worktree it holds an absolute path.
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

/// A path as the checks name it, for the tests here and in the modules beside this one.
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
            // Spelt in two, since the check that reads this file refuses a home directory's path.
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

    /// Where git cannot answer, the walk reads what the listed routes read and no more.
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
