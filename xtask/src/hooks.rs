// SPDX-License-Identifier: GPL-3.0-or-later

//! `install-hooks`, and the tests that run the tree's own hooks on real messages.

use std::path::Path;
use std::process::{Command, ExitCode};

use crate::repo_root;

const HOOKS: &[&str] = &["commit-msg", "pre-commit"];

/// `core.hooksPath`, not copies, so an edited hook takes effect at once. Hooks are not cloned.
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
                // git skips a hook it cannot execute, with a hint a GUI client hides.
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

/// Where the platform has an execute bit; elsewhere a file is all git asks.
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

/// Every test here runs a hook as a shell script, so the module is built only where one can run.
#[cfg(all(test, unix))]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use crate::repo_root;
    use crate::rules::{NOT_ALLOWED, PLANNING_WORDS, first_person, planning_label};
    use crate::tree::git;

    /// Runs a hook on a message from the repository's root, as git does, and says if it passed.
    fn hook_passes(hook: &str, message: &str) -> bool {
        hook_passes_at(hook, message, &repo_root(), None)
    }

    /// The same from `dir`, naming the commit as CI does for a stored message. Each call writes its
    /// own file, since the tests that call it run at once in one process.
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

    /// A tab between the word and its number is a label to both readers of the rule.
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

    /// `git commit -v` hands the hook the staged diff below a scissors line, which git drops only
    /// once the hook has run, so nothing below it is the message.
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

    /// The handcrafted count moves only with a declaration, as the bench does: a staged change to
    /// its file needs one `Handcrafted:` trailer that agrees with it.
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

    /// A commit that falls back to building the checker says so, so cargo never runs unseen; a
    /// stand-in `cargo` on the path answers for it here.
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

    /// A built checker older than any of `xtask`'s sources is rebuilt, not only one older than
    /// `main.rs`; one newer than all of them is used as it is.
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

    /// A fixup is exempt only where it is written, before the rebase that folds it, so a merge
    /// without autosquash cannot land one that CI did not read.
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

    /// A public message is held to the words a public document is, and the record's is not.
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

    /// GitHub's merge puts the title on line 3, where it reads as a subject and not a trailer.
    #[test]
    fn a_pull_request_title_shaped_word_colon_is_not_a_trailer() {
        let merge = "Merge pull request #12 from someone/branch\n\nSearch: null-move pruning\n";
        assert!(hook_passes("check-message-metadata", merge));
        let body = "Change the search\n\nSearch: null-move pruning\n";
        assert!(!hook_passes("check-message-metadata", body));
    }
}
