// SPDX-License-Identifier: GPL-3.0-or-later

//! `check-changelog`: every version tag and the workspace version have an entry, in order and
//! dated.

use std::process::ExitCode;

use crate::repo_root;
use crate::tree::git;

/// What `check-changelog` leaves unread, printed after its verdict whatever the verdict.
pub(crate) const CHANGELOG_NOT_EXAMINED: &[&str] = &[
    "what an entry says (its presence and its heading's shape are checked)",
    "tags this clone has not fetched (the tags are the local clone's)",
];

struct Heading {
    line: usize,
    label: String,
    date: Option<String>,
}

/// Digits only, so `+1` or an empty part is not a version; a candidate is `-rc.` and a fourth run.
fn parse_version(s: &str) -> Option<Version> {
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    let (release, candidate) = match s.split_once("-rc.") {
        Some((release, n)) if digits(n) => (release, n.parse().ok()?),
        Some(_) => return None,
        None => (s, RELEASE),
    };
    let parts: Vec<&str> = release.split('.').collect();
    if parts.len() != 3 || !parts.iter().all(|p| digits(p)) {
        return None;
    }
    Some((
        parts[0].parse().ok()?,
        parts[1].parse().ok()?,
        parts[2].parse().ok()?,
        candidate,
    ))
}

/// Major, minor, patch and the candidate's number.
type Version = (u64, u64, u64, u64);

/// The fourth part of a release's version, so a candidate, `x.y.z-rc.N`, sorts below it.
const RELEASE: u64 = u64::MAX;

/// A month and a day that can exist, not only the shape.
fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    let shaped = b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        });
    let number = |range: std::ops::Range<usize>| s[range].parse::<u32>().unwrap_or(0);
    shaped && (1..=12).contains(&number(5..7)) && (1..=31).contains(&number(8..10))
}

fn workspace_version(manifest: &str) -> Option<String> {
    let mut in_section = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            in_section = line == "[workspace.package]";
        } else if in_section && line.split('=').next().map(str::trim) == Some("version") {
            return line.split('"').nth(1).map(str::to_string);
        }
    }
    None
}

/// `[Unreleased]` is checked against nothing, being ahead of every tag.
fn changelog_problems(changelog: &str, tags: &[String], version: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut headings = Vec::new();
    let mut links = Vec::new();
    for (i, line) in changelog.lines().enumerate() {
        if let Some(rest) = line.strip_prefix("## [") {
            let Some((label, after)) = rest.split_once(']') else {
                out.push(format!("line {}: a heading with no closing `]`", i + 1));
                continue;
            };
            let date = after.strip_prefix(" - ").map(str::to_string);
            if date.is_none() && !after.is_empty() {
                out.push(format!(
                    "line {}: `{line}` is not `## [version] - YYYY-MM-DD`",
                    i + 1
                ));
            }
            headings.push(Heading {
                line: i + 1,
                label: label.to_string(),
                date,
            });
        } else if let Some((label, _)) = line.strip_prefix('[').and_then(|r| r.split_once("]: ")) {
            links.push(label.to_string());
        }
    }

    let mut previous: Option<(&Heading, Version)> = None;
    for (index, h) in headings.iter().enumerate() {
        if !links.contains(&h.label) {
            out.push(format!(
                "line {}: `[{}]` has no link definition at the foot",
                h.line, h.label
            ));
        }
        if h.label == "Unreleased" {
            if index != 0 || h.date.is_some() {
                out.push(format!(
                    "line {}: `[Unreleased]` must be the first heading, with no date",
                    h.line
                ));
            }
            continue;
        }
        let Some(v) = parse_version(&h.label) else {
            out.push(format!(
                "line {}: `{}` is not an x.y.z or x.y.z-rc.N version",
                h.line, h.label
            ));
            continue;
        };
        match &h.date {
            Some(d) if is_iso_date(d) => {}
            _ => out.push(format!(
                "line {}: `{}` needs a date, `- YYYY-MM-DD`",
                h.line, h.label
            )),
        }
        if let Some((p, pv)) = previous {
            if v >= pv {
                out.push(format!(
                    "line {}: `{}` is not older than `{}` above it",
                    h.line, h.label, p.label
                ));
            } else if h.date > p.date {
                out.push(format!(
                    "line {}: `{}` is dated after `{}` above it",
                    h.line, h.label, p.label
                ));
            }
        }
        if !tags.contains(&h.label) && h.label != version {
            out.push(format!(
                "line {}: `{}` is neither a tag nor the workspace version",
                h.line, h.label
            ));
        }
        previous = Some((h, v));
    }

    let has = |label: &str| headings.iter().any(|h| h.label == label);
    // A candidate's entry is renamed by the release after it, so only a release's tag needs one.
    for tag in tags
        .iter()
        .filter(|t| matches!(parse_version(t), Some((.., RELEASE))))
    {
        if !has(tag) {
            out.push(format!("tag `{tag}` has no `## [{tag}]` entry"));
        }
    }
    if !has(version) {
        out.push(format!(
            "the workspace version `{version}` has no `## [{version}]` entry"
        ));
    }
    out
}

/// No tags is a failure, because a shallow checkout fetches none.
pub(crate) fn check_changelog() -> ExitCode {
    let root = repo_root();
    let read =
        |name: &str| std::fs::read_to_string(root.join(name)).map_err(|e| format!("{name}: {e}"));
    let problems = (|| -> Result<Vec<String>, String> {
        let changelog = read("CHANGELOG.md")?;
        let version = workspace_version(&read("Cargo.toml")?)
            .ok_or_else(|| "Cargo.toml: no `version` under `[workspace.package]`".to_string())?;
        let tags: Vec<String> = String::from_utf8_lossy(&git(&root, &["tag", "--list"])?)
            .lines()
            .map(str::to_string)
            .collect();
        if tags.is_empty() {
            return Err("git lists no tags, so there is nothing to check against".to_string());
        }
        Ok(changelog_problems(&changelog, &tags, &version))
    })();
    match problems {
        Ok(p) if p.is_empty() => {
            println!(
                "check-changelog: every release tag and the workspace version have an entry; \
                 a pre-release tag is covered by its release's entry"
            );
            ExitCode::SUCCESS
        }
        Ok(p) => {
            for problem in &p {
                eprintln!("CHANGELOG.md: {problem}");
            }
            eprintln!("\ncheck-changelog: {} problem(s).", p.len());
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("xtask check-changelog: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::changelog::{
        RELEASE, changelog_problems, is_iso_date, parse_version, workspace_version,
    };

    fn tags(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    const GOOD: &str = "\
# Changelog

## [Unreleased]

- Something not yet in a version.

## [0.2.0] - 2026-02-01

## [0.1.0] - 2026-01-01

[Unreleased]: https://example.invalid/compare/0.2.0...main
[0.2.0]: https://example.invalid/compare/0.1.0...0.2.0
[0.1.0]: https://example.invalid/tree/0.1.0
";

    #[test]
    fn a_changelog_with_every_tag_passes_and_unreleased_is_not_a_version() {
        assert_eq!(
            changelog_problems(GOOD, &tags(&["0.1.0", "0.2.0"]), "0.2.0"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_tag_with_no_entry_fails() {
        let out = changelog_problems(GOOD, &tags(&["0.1.0", "0.2.0", "0.2.1"]), "0.2.0");
        assert_eq!(
            out,
            vec!["tag `0.2.1` has no `## [0.2.1]` entry".to_string()]
        );
    }

    #[test]
    fn a_cut_fails_until_its_entry_exists_and_passes_before_its_tag() {
        let out = changelog_problems(GOOD, &tags(&["0.1.0", "0.2.0"]), "0.2.1");
        assert_eq!(
            out,
            vec!["the workspace version `0.2.1` has no `## [0.2.1]` entry".to_string()]
        );
        let cut = GOOD
            .replace("## [0.2.0]", "## [0.2.1] - 2026-03-01\n\n## [0.2.0]")
            .replace("[0.2.0]: ", "[0.2.1]: https://example.invalid/x\n[0.2.0]: ");
        assert_eq!(
            changelog_problems(&cut, &tags(&["0.1.0", "0.2.0"]), "0.2.1"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn an_entry_for_a_version_that_is_neither_tagged_nor_current_fails() {
        let out = changelog_problems(GOOD, &tags(&["0.1.0"]), "0.1.0");
        assert_eq!(
            out,
            vec!["line 7: `0.2.0` is neither a tag nor the workspace version".to_string()]
        );
    }

    #[test]
    fn order_dates_links_and_the_place_of_unreleased_are_checked() {
        let swapped = GOOD.replace("## [0.2.0] - 2026-02-01", "## [0.0.9] - 2026-02-01");
        assert!(
            changelog_problems(&swapped, &tags(&["0.1.0", "0.0.9"]), "0.1.0")
                .iter()
                .any(|p| p.contains("is not older than"))
        );
        let undated = GOOD.replace("## [0.1.0] - 2026-01-01", "## [0.1.0]");
        assert!(
            changelog_problems(&undated, &tags(&["0.1.0", "0.2.0"]), "0.2.0")
                .iter()
                .any(|p| p.contains("needs a date"))
        );
        let unlinked = GOOD.replace("[0.1.0]: https://example.invalid/tree/0.1.0\n", "");
        assert!(
            changelog_problems(&unlinked, &tags(&["0.1.0", "0.2.0"]), "0.2.0")
                .iter()
                .any(|p| p.contains("no link definition"))
        );
        let late = GOOD
            .replace("## [Unreleased]\n", "")
            .replace("[0.1.0]: https", "## [Unreleased]\n\n[0.1.0]: https");
        assert!(
            changelog_problems(&late, &tags(&["0.1.0", "0.2.0"]), "0.2.0")
                .iter()
                .any(|p| p.contains("must be the first heading"))
        );
    }

    /// A candidate's own heading, `## [0.3.0-rc.1]`, while it is the workspace version.
    const CANDIDATE: &str = "\
# Changelog

## [Unreleased]

## [0.3.0-rc.1] - 2026-03-01

## [0.2.0] - 2026-02-01

## [0.1.0] - 2026-01-01

[Unreleased]: https://example.invalid/compare/0.3.0-rc.1...main
[0.3.0-rc.1]: https://example.invalid/compare/0.2.0...0.3.0-rc.1
[0.2.0]: https://example.invalid/compare/0.1.0...0.2.0
[0.1.0]: https://example.invalid/tree/0.1.0
";

    #[test]
    fn a_release_candidate_has_its_entry_while_it_is_the_workspace_version() {
        assert_eq!(
            changelog_problems(CANDIDATE, &tags(&["0.1.0", "0.2.0"]), "0.3.0-rc.1"),
            Vec::<String>::new()
        );
        assert_eq!(
            changelog_problems(
                CANDIDATE,
                &tags(&["0.1.0", "0.2.0", "0.3.0-rc.1"]),
                "0.3.0-rc.1"
            ),
            Vec::<String>::new()
        );
    }

    /// The release after its candidates renames their one entry, so no candidate's tag needs one.
    #[test]
    fn the_release_after_its_candidates_needs_no_entry_for_them() {
        let released = CANDIDATE.replace("0.3.0-rc.1", "0.3.0");
        assert_eq!(
            changelog_problems(
                &released,
                &tags(&["0.1.0", "0.2.0", "0.3.0-rc.1", "0.3.0-rc.2"]),
                "0.3.0"
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_candidate_sorts_below_its_release_and_above_the_one_before() {
        assert!(parse_version("0.6.0-rc.1") < parse_version("0.6.0-rc.2"));
        assert!(parse_version("0.6.0-rc.2") < parse_version("0.6.0"));
        assert!(parse_version("0.5.23") < parse_version("0.6.0-rc.1"));
        for bad in [
            "0.6.0-rc.",
            "0.6.0-rc.x",
            "0.6.0-beta.1",
            "0.6.0-rc.1-rc.2",
            "0.6.0+1",
        ] {
            assert_eq!(parse_version(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_workspace_version_is_read_from_its_own_section_only() {
        let manifest =
            "[package]\nversion = \"9.9.9\"\n\n[workspace.package]\nversion      = \"0.5.4\"\n";
        assert_eq!(workspace_version(manifest).as_deref(), Some("0.5.4"));
        assert_eq!(workspace_version("[package]\nversion = \"1.0.0\"\n"), None);
    }

    #[test]
    fn a_version_is_three_runs_of_digits() {
        assert_eq!(parse_version("0.4.10"), Some((0, 4, 10, RELEASE)));
        assert_eq!(parse_version("0.6.0-rc.2"), Some((0, 6, 0, 2)));
        for bad in ["0.4", "0.4.1.2", "0.+4.1", "v0.4.1", "0..1", "Unreleased"] {
            assert_eq!(parse_version(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_date_has_a_month_and_a_day_that_exist() {
        for good in ["2026-11-05", "2026-01-31", "2026-12-01"] {
            assert!(is_iso_date(good), "{good}");
        }
        for bad in [
            "2026-13-45",
            "2026-00-10",
            "2026-11-00",
            "2026-11-32",
            "2026-1-05",
            "2026/11/05",
            "26-11-05x",
        ] {
            assert!(!is_iso_date(bad), "{bad}");
        }
    }
}
