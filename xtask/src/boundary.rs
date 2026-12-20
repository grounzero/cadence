// SPDX-License-Identifier: GPL-3.0-or-later

//! `check-boundary`: the files a whole-tree or a staged run reads, and the report of what the
//! rules refused in them.

use std::path::Path;
use std::process::ExitCode;

use crate::repo_root;
use crate::rules::{scan, unlisted_markdown};
use crate::tree::{Source, git, index_paths, not_source, staged_changes, working_paths};

/// What `check-boundary` leaves unread, printed after its verdict whatever the verdict.
/// The rules file is skipped because it spells the rules out, and the exact-name sweep run
/// outside this tree still reads it.
pub(crate) const BOUNDARY_NOT_EXAMINED: &[&str] = &[
    "xtask/src/rules.rs, which spells the rules out",
    "files git ignores, which a whole-tree read leaves out as not source",
    "commit messages (.githooks/check-message-metadata reads them)",
    "exact names from outside this tree (a list of them here would inventory what is withheld)",
    "nnue/net.cdnn, the embedded net, whose weights are not text",
    "Markdown under any extension but .md (.markdown, .mdx), which the public list does not cover",
];

/// Added to [`BOUNDARY_NOT_EXAMINED`] when only the index is read.
pub(crate) const STAGED_NOT_EXAMINED: &str =
    "files this commit does not add or change, and deleted ones (CI reads the whole tree)";

fn boundary_inputs(root: &Path, source: Source) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    match source {
        Source::WorkingTree => {
            let mut paths = working_paths(root)?;
            paths.sort();
            for path in paths {
                let rel = path.strip_prefix(root).unwrap_or(&path);
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                let text = std::fs::read(&path)
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .map_err(|e| format!("{rel_str}: unreadable: {e}"))?;
                out.push((rel_str, text));
            }
        }
        Source::Index => {
            let mut paths = staged_changes(root)?;
            paths.sort();
            for rel in paths {
                if not_source(&rel) {
                    continue;
                }
                let text = String::from_utf8_lossy(&git(root, &["show", &format!(":{rel}")])?)
                    .into_owned();
                out.push((rel, text));
            }
        }
    }
    Ok(out)
}

/// A whole-tree read of no file would pass anything, so it is a check that did not run; a staged
/// read of none is an empty or deletion-only commit.
fn read_nothing(source: Source, files: usize) -> bool {
    source == Source::WorkingTree && files == 0
}

/// The one file the scan does not read, because it spells out the shapes it refuses.
const RULES_FILE: &str = "xtask/src/rules.rs";

/// A problem's file, line and reason; line 0 is the file itself.
type Problem = (String, usize, String);

/// The reason a Markdown file off the list is refused, naming where the list is.
const UNLISTED_MARKDOWN: &str =
    "a Markdown file not on the public list (PUBLIC_MARKDOWN in xtask/src/rules.rs)";

/// The files read under `root` and every problem in them, or `None` where a whole-tree read found
/// no file, which is a check that did not run.
fn boundary_problems(root: &Path, source: Source) -> Result<Option<(usize, Vec<Problem>)>, String> {
    let inputs = boundary_inputs(root, source)?;
    if read_nothing(source, inputs.len()) {
        return Ok(None);
    }
    // Against the index in a staged run, because that is what the commit publishes.
    let cached = if source == Source::Index {
        Some(index_paths(root)?)
    } else {
        None
    };
    let resolves = |token: &str| match &cached {
        Some(paths) => paths
            .iter()
            .any(|p| p == token || p.starts_with(&format!("{token}/"))),
        None => root.join(token).exists(),
    };

    let mut bad = Vec::new();
    for (rel_str, text) in &inputs {
        if unlisted_markdown(rel_str) {
            bad.push((rel_str.clone(), 0, UNLISTED_MARKDOWN.to_string()));
        }
        if rel_str == RULES_FILE {
            continue;
        }
        for (line, reason) in scan(rel_str, text, &resolves) {
            bad.push((rel_str.clone(), line, reason));
        }
    }
    Ok(Some((inputs.len(), bad)))
}

pub(crate) fn check_boundary(source: Source) -> ExitCode {
    let root = repo_root();
    let (read, bad) = match boundary_problems(&root, source) {
        Ok(Some(found)) => found,
        Ok(None) => {
            eprintln!(
                "check-boundary: DID NOT RUN: read no file under {}",
                root.display()
            );
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("xtask check-boundary: {e}");
            return ExitCode::FAILURE;
        }
    };

    let what = match source {
        Source::WorkingTree => "file(s)",
        Source::Index => "staged file(s)",
    };
    if bad.is_empty() {
        println!("check-boundary: {read} {what} OK");
        return ExitCode::SUCCESS;
    }
    for (path, line, reason) in &bad {
        if *line == 0 {
            eprintln!("{path}: {reason}");
        } else {
            eprintln!("{path}:{line}: {reason}");
        }
    }
    eprintln!(
        "\ncheck-boundary: {} problem(s) in {read} {what}.",
        bad.len()
    );
    eprintln!("The boundary is one-way, the punctuation is ASCII outside the exempt list in");
    eprintln!(
        "xtask/src/rules.rs, and a deferral names its condition rather than a numbered step."
    );
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use crate::boundary::{
        BOUNDARY_NOT_EXAMINED, RULES_FILE, UNLISTED_MARKDOWN, boundary_inputs, boundary_problems,
        read_nothing,
    };
    use crate::repo_root;
    use crate::tree::{NET_FILE, Source, git, staged_changes};

    /// The skip is printed, and the path is kept from line-ending normalisation on every platform.
    #[test]
    fn the_net_skip_is_stated_and_its_path_is_not_text() {
        assert!(
            BOUNDARY_NOT_EXAMINED
                .iter()
                .any(|s| s.starts_with(&format!("{NET_FILE},"))),
            "the skip is not listed"
        );
        let attributes = std::fs::read_to_string(repo_root().join(".gitattributes"))
            .expect("read .gitattributes");
        assert!(
            attributes
                .lines()
                .any(|l| l.split_whitespace().eq([NET_FILE, "-text"])),
            "no `{NET_FILE} -text` line in .gitattributes"
        );
    }

    #[test]
    fn a_whole_tree_read_of_no_file_is_refused_and_an_empty_commit_is_not() {
        assert!(read_nothing(Source::WorkingTree, 0));
        assert!(!read_nothing(Source::WorkingTree, 1));
        assert!(!read_nothing(Source::Index, 0));
    }

    /// Each of the checker's own files with a refused name planted in it, in a scratch tree: the
    /// check refuses it in every file but the rules, so only what spells the rules out goes unread.
    #[test]
    fn a_name_planted_in_any_checker_file_but_the_rules_is_refused() {
        let scratch = std::env::temp_dir().join(format!("xtask-planted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(scratch.join("xtask/src")).unwrap();
        let planted = ["// See NOTES_X", ".m", "d for more.\n"].concat();
        let mut files = Vec::new();
        for entry in std::fs::read_dir(repo_root().join("xtask/src")).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            std::fs::write(scratch.join("xtask/src").join(&name), &planted).unwrap();
            files.push(format!("xtask/src/{name}"));
        }
        let found = boundary_problems(&scratch, Source::WorkingTree);
        let _ = std::fs::remove_dir_all(&scratch);
        let (read, bad) = found.unwrap().expect("the scratch tree is read");
        assert_eq!(read, files.len());
        assert!(
            files.len() > 1,
            "the checker is one file, so skipping the rules skips all of it"
        );
        for file in &files {
            let refused = bad.iter().any(|(path, _, _)| path == file);
            assert_eq!(refused, file != RULES_FILE, "{file}");
        }
    }

    /// A scratch tree: a listed Markdown file passes, and one off the list is refused as a file
    /// whatever it holds.
    #[test]
    fn a_markdown_file_off_the_public_list_is_refused() {
        let scratch = std::env::temp_dir().join(format!("xtask-markdown-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        // Assembled, so this file names no Markdown that is not here.
        let off = [
            ["notes", ".m", "d"].concat(),
            ["plans/Plan", ".M", "D"].concat(),
        ];
        std::fs::create_dir_all(scratch.join("docs/testing")).unwrap();
        std::fs::create_dir_all(scratch.join("plans")).unwrap();
        let listed = ["README.md", "docs/testing/perft.md"];
        for rel in listed.iter().copied().chain(off.iter().map(String::as_str)) {
            std::fs::write(scratch.join(rel), "Plain text.\n").unwrap();
        }
        let found = boundary_problems(&scratch, Source::WorkingTree);
        let _ = std::fs::remove_dir_all(&scratch);
        let (read, bad) = found.unwrap().expect("the scratch tree is read");
        assert_eq!(read, 4);
        let refused: Vec<(&str, usize, &str)> = bad
            .iter()
            .map(|(path, line, reason)| (path.as_str(), *line, reason.as_str()))
            .collect();
        assert_eq!(
            refused,
            [
                (off[0].as_str(), 0, UNLISTED_MARKDOWN),
                (off[1].as_str(), 0, UNLISTED_MARKDOWN),
            ]
        );
    }

    /// A scratch repository, since both read git: a file git ignores is not read, and a staged read
    /// takes what the commit adds.
    #[test]
    fn the_tree_read_skips_what_git_ignores_and_the_staged_read_takes_the_commit() {
        let root = std::env::temp_dir().join(format!("xtask-inputs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("fetched")).unwrap();
        let run = |args: &[&str]| git(&root, args).unwrap();
        run(&["init", "-q"]);
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::write(root.join(".git/info/exclude"), "fetched/\n").unwrap();
        std::fs::write(root.join("fetched/table.bin"), [0xff_u8, 0xfe]).unwrap();
        std::fs::write(root.join("src/kept.rs"), "kept").unwrap();
        std::fs::write(root.join("src/also.rs"), "also").unwrap();
        run(&["add", "src/kept.rs", "src/also.rs"]);
        let read: Vec<String> = boundary_inputs(&root, Source::WorkingTree)
            .unwrap()
            .into_iter()
            .map(|(rel, _)| rel)
            .collect();
        assert_eq!(read, ["src/also.rs", "src/kept.rs"]);
        let mut staged = staged_changes(&root).unwrap();
        staged.sort();
        assert_eq!(staged, ["src/also.rs", "src/kept.rs"], "the first commit");
        run(&[
            "-c",
            "user.name=xtask",
            "-c",
            "user.email=xtask@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=.git/hooks",
            "commit",
            "-q",
            "-m",
            "kept",
        ]);
        std::fs::write(root.join("src/new.rs"), "new").unwrap();
        run(&["add", "src/new.rs"]);
        assert_eq!(staged_changes(&root).unwrap(), ["src/new.rs"]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
