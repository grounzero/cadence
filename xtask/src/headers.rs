// SPDX-License-Identifier: GPL-3.0-or-later

//! `check-headers`: the licence line every Rust file opens with and every script carries second.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::repo_root;
use crate::tree::{SKIP_DIRS, working_paths};

/// The copyright notice lives in `LICENSE`, so a name or year change is one edit.
const HEADER: &str = "// SPDX-License-Identifier: GPL-3.0-or-later";

/// A shell script's tag, on line 2 because the interpreter line must be first.
const SCRIPT_HEADER: &str = "# SPDX-License-Identifier: GPL-3.0-or-later";

/// What `check-headers` leaves unread, printed after its verdict whatever the verdict.
pub(crate) const HEADERS_NOT_EXAMINED: &[&str] = &[
    "files other than Rust and those opening with an interpreter line or named `.sh`, which nothing reads for a licence line",
    "the directories in SKIP_DIRS",
];

pub(crate) fn check_headers() -> ExitCode {
    let root = repo_root();
    let mut files = Vec::new();
    if let Err(e) = collect_rs(&root, &mut files) {
        eprintln!("xtask check-headers: {e}");
        return ExitCode::FAILURE;
    }
    files.sort();
    // As check-boundary refuses a whole-tree read of nothing: a pass over no file passes anything.
    if files.is_empty() {
        eprintln!(
            "check-headers: DID NOT RUN: found no .rs file under {}",
            root.display()
        );
        return ExitCode::FAILURE;
    }

    let mut bad = Vec::new();
    for path in &files {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                if let Some(reason) = header_defect(&text) {
                    bad.push((path.clone(), reason));
                }
            }
            Err(e) => bad.push((path.clone(), format!("unreadable: {e}"))),
        }
    }

    let scripts = match scripts(&root) {
        Ok(scripts) => scripts,
        Err(e) => {
            eprintln!("xtask check-headers: {e}");
            return ExitCode::FAILURE;
        }
    };
    // The tree ships its hooks, so a read that finds no script looked in the wrong place.
    if scripts.is_empty() {
        eprintln!(
            "check-headers: DID NOT RUN: found no script under {}",
            root.display()
        );
        return ExitCode::FAILURE;
    }
    for (path, text) in &scripts {
        if let Some(reason) = script_header_defect(&String::from_utf8_lossy(text)) {
            bad.push((path.clone(), reason));
        }
    }
    let total = files.len() + scripts.len();

    if bad.is_empty() {
        println!("check-headers: {total} file(s) OK");
        return ExitCode::SUCCESS;
    }

    for (path, reason) in &bad {
        let shown = path.strip_prefix(&root).unwrap_or(path);
        eprintln!("{}: {reason}", shown.display());
    }
    eprintln!(
        "\ncheck-headers: {} of {total} file(s) missing or misquoting the SPDX tag.",
        bad.len()
    );
    eprintln!("\nEvery .rs file must open with this exact line:\n");
    eprintln!("{HEADER}");
    eprintln!("\nand every script must carry this one as its line 2:\n");
    eprintln!("{SCRIPT_HEADER}");
    ExitCode::FAILURE
}

/// A script is marked by its interpreter line or by its `.sh` name, so none is listed by hand.
/// A Rust file is never one: its inner attribute opens the same way.
fn is_script(rel: &str, text: &[u8]) -> bool {
    let rust = Path::new(rel).extension().is_some_and(|e| e == "rs");
    let shell = Path::new(rel).extension().is_some_and(|e| e == "sh");
    !rust && (shell || (text.starts_with(b"#!") && !text.starts_with(b"#![")))
}

/// Every script among the files the boundary check reads, each with its bytes.
fn scripts(root: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
    let mut found = Vec::new();
    for path in working_paths(root)? {
        let rel = path.strip_prefix(root).unwrap_or(&path);
        let rel = rel.to_string_lossy().replace('\\', "/");
        let text = std::fs::read(&path).map_err(|e| format!("{rel}: unreadable: {e}"))?;
        if is_script(&rel, &text) {
            found.push((path, text));
        }
    }
    found.sort();
    Ok(found)
}

fn header_defect(text: &str) -> Option<String> {
    match text.lines().next() {
        Some(line) if line == HEADER => None,
        Some(line) => Some(format!("line 1: expected `{HEADER}`, found `{line}`")),
        None => Some("file is empty".to_string()),
    }
}

fn script_header_defect(text: &str) -> Option<String> {
    let mut lines = text.lines();
    match (lines.next(), lines.next()) {
        (Some(first), Some(line)) if first.starts_with("#!") && line == SCRIPT_HEADER => None,
        (Some(first), _) if !first.starts_with("#!") => Some(format!(
            "line 1: expected an interpreter line, found `{first}`"
        )),
        (_, Some(line)) => Some(format!(
            "line 2: expected `{SCRIPT_HEADER}`, found `{line}`"
        )),
        _ => Some("no line 2".to_string()),
    }
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let ty = entry.file_type()?;
        if ty.is_dir() {
            let name = entry.file_name();
            if SKIP_DIRS.iter().any(|s| *s == name) {
                continue;
            }
            collect_rs(&path, out)?;
        } else if ty.is_file() && path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::headers::{
        HEADER, SCRIPT_HEADER, header_defect, is_script, script_header_defect, scripts,
    };
    use crate::repo_root;
    use crate::tree::{git, rel_of};

    #[test]
    fn the_header_is_the_exact_first_line() {
        assert_eq!(header_defect(&format!("{HEADER}\nfn main() {{}}\n")), None);
        for text in [
            String::new(),
            format!("\n{HEADER}\n"),
            format!(" {HEADER}\n"),
            "// SPDX-License-Identifier: GPL-3.0-only\n".to_string(),
        ] {
            assert!(header_defect(&text).is_some(), "{text:?}");
        }
    }

    #[test]
    fn a_script_carries_the_header_on_line_two() {
        assert_eq!(
            script_header_defect(&format!("#!/bin/sh\n{SCRIPT_HEADER}\necho\n")),
            None
        );
        for text in [
            String::new(),
            "#!/bin/sh\n".to_string(),
            format!("{SCRIPT_HEADER}\n#!/bin/sh\n"),
            "#!/bin/sh\n#\n".to_string(),
            "#!/bin/sh\n# SPDX-License-Identifier: GPL-3.0-only\n".to_string(),
        ] {
            assert!(script_header_defect(&text).is_some(), "{text:?}");
        }
    }

    #[test]
    fn a_script_is_one_by_its_interpreter_line_or_its_name() {
        for (rel, text) in [
            (".githooks/pre-commit", "#!/bin/sh\n"),
            ("install.sh", "#!/usr/bin/env bash\n"),
            ("tools/unmarked.sh", "echo\n"),
            ("openbench/setup.py", "#!/usr/bin/env python3\n"),
        ] {
            assert!(is_script(rel, text.as_bytes()), "{rel} is not read");
        }
        for (rel, text) in [
            ("core/src/lib.rs", "#![forbid(unsafe_code)]\n"),
            ("build.rs", "#!/bin/sh\n"),
            ("notes.txt", "#![no interpreter]\n"),
            ("module.py", "# a module\n"),
            ("README.md", "# Cadence\n"),
            ("empty", ""),
        ] {
            assert!(
                !is_script(rel, text.as_bytes()),
                "{rel} is read as a script"
            );
        }
    }

    /// A scratch repository, since the list comes from git: no script is named anywhere.
    #[test]
    fn every_script_git_shows_is_found_wherever_it_sits() {
        let root = std::env::temp_dir().join(format!("xtask-scripts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["hooks", "ci", "src", "target"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        git(&root, &["init", "-q"]).unwrap();
        std::fs::write(root.join("hooks/check"), "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::write(root.join("ci/unmarked.sh"), "exit 0\n").unwrap();
        std::fs::write(root.join("src/lib.rs"), "#![forbid(unsafe_code)]\n").unwrap();
        std::fs::write(root.join("target/built"), "#!/bin/sh\n").unwrap();
        git(&root, &["add", "hooks/check", "src/lib.rs"]).unwrap();
        let found: Vec<String> = scripts(&root)
            .unwrap()
            .into_iter()
            .map(|(path, _)| rel_of(&root, &path))
            .collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found, ["ci/unmarked.sh", "hooks/check"]);
    }

    /// The scripts the build and the hooks cannot do without, so a list that lost one fails here.
    #[test]
    fn this_tree_s_own_scripts_are_among_those_found() {
        let root = repo_root();
        let found: Vec<String> = scripts(&root)
            .unwrap()
            .into_iter()
            .map(|(path, _)| rel_of(&root, &path))
            .collect();
        for rel in [
            ".githooks/commit-msg",
            ".githooks/pre-commit",
            ".github/check-vector-update.sh",
            "install.sh",
        ] {
            assert!(
                found.iter().any(|f| f == rel),
                "{rel} is not read: {found:?}"
            );
        }
    }
}
