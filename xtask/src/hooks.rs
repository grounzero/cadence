// SPDX-License-Identifier: GPL-3.0-or-later

//! `install-hooks`, and tests that run the repository's own hooks on real messages.

use std::path::Path;
use std::process::{Command, ExitCode};

use crate::repo_root;

const HOOKS: &[&str] = &["commit-msg", "pre-commit"];

/// Points git at the directory instead of copying the hooks, so that an edited hook takes effect at
/// once. Cloning does not carry this setting, so each clone must run it.
pub(crate) fn install_hooks() -> ExitCode {
    let root = repo_root();
    let hooks = root.join(".githooks");
    if !hooks.is_dir() {
        eprintln!("install-hooks: {} does not exist", hooks.display());
        return ExitCode::FAILURE;
    }

    let status = Command::new("git")
        .current_dir(&root)
        .args(["config", "core.hooksPath", ".githooks"])
        .status();

    match status {
        Ok(s) if s.success() => {
            println!("install-hooks: core.hooksPath = .githooks");
            let mut all = true;
            for hook in HOOKS {
                let p = hooks.join(hook);
                // Git skips a hook that it cannot execute and prints only a hint, so this names
                // each one that it would skip.
                let state = if !p.is_file() {
                    "MISSING"
                } else if !executable(&p) {
                    "NOT EXECUTABLE"
                } else {
                    "ok"
                };
                all &= state == "ok";
                println!("  {state:<14} {hook}");
            }
            if all {
                ExitCode::SUCCESS
            } else {
                eprintln!("install-hooks: a hook above will not run; restore it with its mode");
                ExitCode::FAILURE
            }
        }
        Ok(s) => {
            eprintln!("install-hooks: git config exited with {s}");
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("install-hooks: could not run git: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Only Unix has an execute bit. Elsewhere git asks only that the file is there.
fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Every test here runs a hook as a shell script, so this is built only where a shell can run one.
#[cfg(all(test, unix))]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use crate::repo_root;
    use crate::rules::{NOT_ALLOWED, PLANNING_WORDS, first_person, planning_label};
    use crate::tree::git;

    /// Runs the hook from the repository's root, as git does.
    fn hook_passes(hook: &str, message: &str) -> bool {
        hook_passes_at(hook, message, &repo_root(), None)
    }

    /// `commit` names the commit, as continuous integration does for a stored message. Each call
    /// writes a file of its own, because these tests run at the same time in one process.
    fn hook_passes_at(hook: &str, message: &str, dir: &Path, commit: Option<&str>) -> bool {
        static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let file = std::env::temp_dir().join(format!("xtask-{hook}-{}-{call}", std::process::id()));
        std::fs::write(&file, message).unwrap();
        let out = Command::new("sh")
            .arg(repo_root().join(".githooks").join(hook))
            .arg(&file)
            .args(commit)
            .current_dir(dir)
            .output()
            .unwrap();
        let _ = std::fs::remove_file(&file);
        out.status.success()
    }

    #[test]
    fn the_hook_reads_a_label_across_a_tab_as_the_file_check_does() {
        let label = [
            "Change the search\n\nSee ",
            PLANNING_WORDS[1],
            "\t4 of the plan.\n",
        ]
        .concat();
        assert!(planning_label(&label, NOT_ALLOWED).is_some());
        assert!(!hook_passes("commit-msg", &label), "the hook passed it");
        assert!(hook_passes(
            "commit-msg",
            "Change the search\n\nA line or two.\n"
        ));
    }

    /// `git commit -v` puts the staged diff below a scissors line, and git removes it only after
    /// the hook has run. So nothing below that line is part of the message.
    #[test]
    fn the_hooks_read_nothing_below_the_scissors_line() {
        let message = "Change the search\n\nA line or two.\n\
            # ------------------------ >8 ------------------------\n\
            # Do not modify or remove the line above.\n\
            diff --git a/x b/x\n+let nodes = 0;\n+// see https://example.invalid\n";
        for hook in ["check-message-metadata", "check-bench-declaration"] {
            assert!(hook_passes(hook, message), "{hook} read the diff");
        }
    }

    /// A commit that changes `handcrafted-bench.txt` must declare the new count in one
    /// `Handcrafted:` line, as `Bench:` does for the bench.
    #[test]
    fn a_change_to_the_handcrafted_count_is_declared() {
        let root = std::env::temp_dir().join(format!("xtask-handcrafted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q"]).unwrap();
        std::fs::write(root.join("bench.txt"), "100\n").unwrap();
        std::fs::write(root.join("handcrafted-bench.txt"), "200\n").unwrap();
        git(&root, &["add", "bench.txt", "handcrafted-bench.txt"]).unwrap();
        let passes =
            |message: &str| hook_passes_at("check-bench-declaration", message, &root, None);
        assert!(!passes("Fix a search bug\n\nBench: 100\n"), "undeclared");
        assert!(
            !passes("Fix a search bug\n\nBench: 100\nHandcrafted: 201\n"),
            "wrong count"
        );
        assert!(passes("Fix a search bug\n\nBench: 100\nHandcrafted: 200\n"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The hook may build the checker with cargo, but it must say so. A stand-in `cargo` on the
    /// path keeps this test from building anything.
    #[test]
    fn the_pre_commit_hook_says_when_it_builds_the_checker() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("xtask-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        git(&root, &["init", "-q"]).unwrap();
        let cargo = bin.join("cargo");
        std::fs::write(&cargo, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
        let inherited = std::env::var("PATH").unwrap_or_default();
        let out = Command::new("sh")
            .arg(repo_root().join(".githooks").join("pre-commit"))
            .current_dir(&root)
            .env("PATH", format!("{}:{inherited}", bin.display()))
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&root);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(said.contains("cargo xtask"), "a silent fallback: {said:?}");
    }

    /// The checker must be rebuilt when any of its sources is newer than it, not only `main.rs`.
    #[test]
    fn the_pre_commit_hook_rebuilds_a_checker_older_than_any_xtask_source() {
        use std::os::unix::fs::PermissionsExt;
        use std::time::{Duration, SystemTime};
        let now = SystemTime::now();
        let cases = [
            (None, false),
            (Some("xtask/src/checks.rs"), true),
            (Some("xtask/Cargo.toml"), true),
            (Some("xtask/Cargo.lock"), true),
        ];
        for (index, (newer, rebuilt)) in cases.into_iter().enumerate() {
            let name = format!("xtask-stale-{}-{index}", std::process::id());
            let root = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&root);
            for dir in ["bin", "xtask/src", "xtask/target/debug"] {
                std::fs::create_dir_all(root.join(dir)).unwrap();
            }
            git(&root, &["init", "-q"]).unwrap();
            let script = "#!/bin/sh\nexit 0\n";
            let checker = root.join("xtask/target/debug/xtask");
            for exe in [root.join("bin/cargo"), checker.clone()] {
                std::fs::write(&exe, script).unwrap();
                let mode = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(&exe, mode).unwrap();
            }
            let sources = [
                "xtask/src/main.rs",
                "xtask/src/checks.rs",
                "xtask/Cargo.toml",
                "xtask/Cargo.lock",
            ];
            for source in sources {
                std::fs::write(root.join(source), "").unwrap();
                let age = if Some(source) == newer { 0 } else { 200 };
                set_mtime(&root.join(source), now - Duration::from_secs(age));
            }
            set_mtime(&checker, now - Duration::from_secs(100));
            let inherited = std::env::var("PATH").unwrap_or_default();
            let path = format!("{}:{inherited}", root.join("bin").display());
            let out = Command::new("sh")
                .arg(repo_root().join(".githooks").join("pre-commit"))
                .current_dir(&root)
                .env("PATH", path)
                .output()
                .unwrap();
            let _ = std::fs::remove_dir_all(&root);
            let said = String::from_utf8_lossy(&out.stderr);
            assert_eq!(said.contains("cargo xtask"), rebuilt, "{newer:?}: {said:?}");
        }
    }

    fn set_mtime(path: &Path, when: std::time::SystemTime) {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(when).unwrap();
    }

    /// A fixup is exempt only when it is written, before the rebase that folds it in. Once its
    /// commit is named it is read in full, or a merge without that rebase could land a message no
    /// check had read.
    #[test]
    fn a_fixup_is_read_in_full_once_a_commit_is_named() {
        let root = std::env::temp_dir().join(format!("xtask-fixup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let run = |args: &[&str]| git(&root, args).unwrap();
        run(&["init", "-q"]);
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
            "--allow-empty",
            "-m",
            "empty",
        ]);
        let head = String::from_utf8(run(&["rev-parse", "HEAD"])).unwrap();
        let head = Some(head.trim());
        let clean = "fixup! Change the search\n\nA line or two.\n";
        let linked = "fixup! Change the search\n\nSee https://example.invalid for why.\n";
        assert!(hook_passes("commit-msg", linked), "refused locally");
        assert!(hook_passes_at("commit-msg", clean, &root, head));
        assert!(
            !hook_passes_at("commit-msg", linked, &root, head),
            "passed unread with its commit named"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A public commit message is held to the same words as a public document. One checked with
    /// `--record` is not.
    #[test]
    fn the_message_gate_reads_the_authors_voice_as_the_file_check_does() {
        for line in [
            "It tells us how the engine runs.",
            "We measured it twice.",
            "so we're not sure",
            "Let's try the wider window.",
            "\"we said so\"",
            "The check refuses \"we\", \"us\" and \"our\".",
            "Write `we` nowhere.",
            "A US keyboard layout, four hours, a bonus.",
        ] {
            let message = format!("Change the search\n\n{line}\n");
            assert_eq!(
                hook_passes("check-message-metadata", &message),
                first_person(line).is_none(),
                "{line}"
            );
        }
        assert!(!hook_passes(
            "check-message-metadata",
            "Change our search\n\nA line or two.\n"
        ));
        let file = std::env::temp_dir().join(format!("xtask-record-voice-{}", std::process::id()));
        std::fs::write(&file, "Record a reading\n\nWe measured it twice.\n").unwrap();
        let record = Command::new("sh")
            .arg(repo_root().join(".githooks/check-message-metadata"))
            .arg("--record")
            .arg(&file)
            .current_dir(repo_root())
            .output()
            .unwrap();
        let _ = std::fs::remove_file(&file);
        assert!(record.status.success(), "the record's message was refused");
    }

    /// GitHub's merge commit puts the pull request's title on line 3, where a title such as
    /// `Search: ...` must not be taken for a trailer.
    #[test]
    fn a_pull_request_title_shaped_word_colon_is_not_a_trailer() {
        let merge = "Merge pull request #12 from someone/branch\n\nSearch: null-move pruning\n";
        assert!(hook_passes("check-message-metadata", merge));
        let body = "Change the search\n\nSearch: null-move pruning\n";
        assert!(!hook_passes("check-message-metadata", body));
    }
}
