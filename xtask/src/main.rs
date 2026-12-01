// SPDX-License-Identifier: GPL-3.0-or-later

//! Repository chores, run as `cargo xtask <subcommand>`; not a workspace member.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

/// The copyright notice lives in `LICENSE`, so a name or year change is one edit.
const HEADER: &str = "// SPDX-License-Identifier: GPL-3.0-or-later";

/// A shell script's tag, on line 2 because the interpreter line must be first.
const SCRIPT_HEADER: &str = "# SPDX-License-Identifier: GPL-3.0-or-later";

/// `__pycache__` embeds the compiling machine's absolute paths.
const SKIP_DIRS: &[&str] = &[".git", "target", "__pycache__"];

/// The embedded net's one path: its weights read as stray characters, and its loader checks its
/// header.
const NET_FILE: &str = "nnue/net.cdnn";

const HOOKS: &[&str] = &["commit-msg", "pre-commit"];

/// The SPRT worker's `-T`: the figure depends on concurrency, so it is measured at the
/// worker's.
const DEFAULT_CONCURRENCY: usize = 6;

/// Each pair is dev then base, as the worker benches before every workload.
const DEFAULT_PAIRS: usize = 5;

/// What `check-headers` leaves unread, printed after its verdict whatever the verdict.
const HEADERS_NOT_EXAMINED: &[&str] = &[
    "files other than Rust and those opening with an interpreter line or named `.sh`, which nothing reads for a licence line",
    "the directories in SKIP_DIRS",
];

/// What `check-boundary` leaves unread, printed after its verdict whatever the verdict.
/// The rules file is skipped because it spells the rules out, and the exact-name sweep run
/// outside this tree still reads it.
const BOUNDARY_NOT_EXAMINED: &[&str] = &[
    "xtask/src/main.rs, which spells the rules out",
    "files git ignores, which a whole-tree read leaves out as not source",
    "commit messages (.githooks/check-message-metadata reads them)",
    "exact names from outside this tree (a list of them here would inventory what is withheld)",
    "nnue/net.cdnn, the embedded net, whose weights are not text",
];

/// Added to [`BOUNDARY_NOT_EXAMINED`] when only the index is read.
const STAGED_NOT_EXAMINED: &str =
    "files this commit does not add or change, and deleted ones (CI reads the whole tree)";

/// What `check-changelog` leaves unread, printed after its verdict whatever the verdict.
const CHANGELOG_NOT_EXAMINED: &[&str] = &[
    "what an entry says (its presence and its heading's shape are checked)",
    "tags this clone has not fetched (the tags are the local clone's)",
];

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

fn check_headers() -> ExitCode {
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

// ---------------------------------------------------------------------------
// check-boundary
// ---------------------------------------------------------------------------
//
// Every reference must resolve inside this repository. The rules are shapes, so
// nothing private is named here:
//
//   * a `docs/...` path must exist;
//   * the only capitals `NAME.md` are [`ROOT_DOCUMENTS`], and any other `.md` path must exist;
//   * no home directory's absolute path, [`HOME_PATHS`];
//   * ASCII outside [`ALLOWED_NON_ASCII`] and [`ALLOWED_IN_PLACE`];
//   * no planning noun with a number;
//   * no `ADR` citation;
//   * no `F` with two or three digits in a comment, squares and `noqa:` codes aside.
//
// It cannot see a wrong use of an allowed character, a hyphen standing in for a
// dash, or a planning reference with no number.

/// A character allowed only in named places.
struct InPlace {
    c: char,
    /// Prefixes, so a directory works.
    paths: &'static [&'static str],
    /// Completes "allowed only in...", so the author reads where it may go.
    allowed_only: &'static str,
}

/// Empty; a row needs a character whose every ASCII spelling is worse.
const ALLOWED_IN_PLACE: &[InPlace] = &[];

fn in_place_allowances(rel: &str) -> Vec<char> {
    ALLOWED_IN_PLACE
        .iter()
        .filter(|entry| entry.paths.iter().any(|p| rel.starts_with(p)))
        .map(|entry| entry.c)
        .collect()
}

fn in_place_entry(c: char) -> Option<&'static InPlace> {
    ALLOWED_IN_PLACE.iter().find(|entry| entry.c == c)
}

/// Notation, and the whole list: anything else non-ASCII fails. `µ` is the micro sign, not
/// Greek mu.
const ALLOWED_NON_ASCII: &[char] = &[
    '\u{d7}',   // × dimensions and products
    '\u{b1}',   // ± error bars on an Elo estimate
    '\u{b5}',   // µ microseconds
    '\u{b7}',   // · field separators
    '\u{2192}', // → mapping
    '\u{21d2}', // ⇒ implication
    '\u{2194}', // ↔ equivalence
    '\u{2264}', // ≤
    '\u{2265}', // ≥
    '\u{2260}', // ≠
    '\u{2286}', // ⊆
    '\u{222a}', // ∪
    '\u{3b1}',  // α SPRT error rate
    '\u{3b2}',  // β SPRT error rate
    '\u{3c3}',  // σ standard deviation
    '\u{394}',  // Δ an evaluation delta
    '\u{2500}', // ─ box drawing
    '\u{2502}', // │
    '\u{251c}', // ├
    '\u{2514}', // └
];

/// A numbered plan step means nothing without the plan. Not searched: `step` (a loop stride),
/// `gate` with a letter (test prose), and references with no number.
const PLANNING_WORDS: &[&str] = &[
    "phase",
    "item",
    "gate",
    "task",
    "batch",
    "milestone",
    "checkpoint",
    "review",
];

/// The evaluation's game phase is a number here, so a plan reference in these files is not
/// caught.
const PLANNING_ALLOWED: &[(&str, &str)] = &[
    ("engine/src/eval.rs", "phase"),
    ("engine/tests/eval.rs", "phase"),
];

/// These spell the citation rules out to enforce them; every other rule still reads them.
const CITATION_RULE_FILES: &[&str] = &[".githooks/check-message-metadata"];

/// Adding one publishes a document, so it lands with the file.
const ROOT_DOCUMENTS: &[&str] = &["README.md", "CHANGELOG.md"];

/// Where a machine's home directories live, compared without case, so none is published.
const HOME_PATHS: &[&str] = &["/Users/", "/home/", "C:\\Users\\"];

fn home_path(line: &str) -> Option<&'static str> {
    let lower = line.to_ascii_lowercase();
    HOME_PATHS
        .iter()
        .copied()
        .find(|p| lower.contains(&p.to_ascii_lowercase()))
}

const fn is_path_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/')
}

/// Sentence punctuation is trimmed from the end.
fn docs_tokens(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for (start, _) in line.match_indices("docs/") {
        // `cadence/docs/` is rooted here; `xyzdocs/` is another name.
        if line[..start].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            continue;
        }
        let rest = &line[start..];
        let end = rest.find(|c| !is_path_char(c)).unwrap_or(rest.len());
        out.push(rest[..end].trim_end_matches(['.', '/']));
    }
    out
}

fn caps_md_tokens(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for (at, _) in line.match_indices(".md") {
        if line[at + 3..].starts_with(|c: char| c.is_ascii_alphanumeric()) {
            continue;
        }
        let name_start = line[..at]
            .rfind(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
            .map_or(0, |i| i + c_len(&line[..at], i));
        let name = &line[name_start..at];
        let bounded =
            name_start == 0 || !line[..name_start].ends_with(|c: char| is_path_char(c) && c != '/');
        if name.len() >= 2 && bounded {
            out.push(&line[name_start..at + 3]);
        }
    }
    out
}

/// Every `.md` name with the path written before it, so one that names no file here is caught
/// whatever its case.
fn md_paths(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for (at, _) in line.match_indices(".md") {
        if line[at + 3..].starts_with(|c: char| c.is_ascii_alphanumeric()) {
            continue;
        }
        let start = line[..at]
            .rfind(|c: char| !is_path_char(c))
            .map_or(0, |i| i + c_len(&line[..at], i));
        if start < at {
            out.push(&line[start..at + 3]);
        }
    }
    out
}

/// `path` read from the directory `dir`, its `.` and `..` folded away; `None` where it climbs
/// out of the tree.
fn within_tree(dir: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            name => parts.push(name),
        }
    }
    Some(parts.join("/"))
}

/// A root document's name under a directory names a file, here or in a tree beside this one.
/// It stands only where it is a file from the root or from the directory of `rel`, which cites it.
fn names_a_root_document_elsewhere(
    rel: &str,
    named: &str,
    resolves: &impl Fn(&str) -> bool,
) -> bool {
    let Some((_, file)) = named.rsplit_once('/') else {
        return false;
    };
    if !ROOT_DOCUMENTS.contains(&file) {
        return false;
    }
    let dir = rel.rsplit_once('/').map_or("", |(dir, _)| dir);
    ![within_tree("", named), within_tree(dir, named)]
        .into_iter()
        .flatten()
        .any(|path| resolves(&path))
}

fn c_len(s: &str, i: usize) -> usize {
    s[i..].chars().next().map_or(1, char::len_utf8)
}

/// Named rather than quoted, and told to go: it stands in for nothing.
struct Invisible {
    name: &'static str,
    advice: &'static str,
}

const DELETE: &str = "nothing: delete it. It is invisible and stands in for nothing, \
                      so there is no ASCII spelling to find";

const PLAIN_SPACE: &str = "an ordinary space. This one is invisible and is not one, \
                           which is why it survived being read";

/// Ranges, because std has no Unicode categories and a chore merits no dependency.
fn invisible(c: char) -> Option<Invisible> {
    let (name, advice) = match c {
        '\u{a0}' => ("a no-break space", PLAIN_SPACE),
        '\u{ad}' => ("a soft hyphen", DELETE),
        '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{1680}' => {
            ("a typographic space", PLAIN_SPACE)
        }
        '\u{200b}' => ("a zero-width space", DELETE),
        '\u{200c}' => ("a zero-width non-joiner", DELETE),
        '\u{200d}' => ("a zero-width joiner", DELETE),
        '\u{200e}' | '\u{200f}' => ("a bidirectional mark", DELETE),
        '\u{2028}' => (
            "a line separator",
            "a newline, which is what ends a line here",
        ),
        '\u{2029}' => ("a paragraph separator", "a blank line"),
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => (
            "a bidirectional override",
            "nothing: delete it. It reorders how the line reads without changing \
             what the line holds, which is the whole of its use",
        ),
        '\u{2060}'..='\u{2064}' => ("a word joiner or invisible operator", DELETE),
        '\u{feff}' => (
            "a byte-order mark",
            "nothing: delete it. UTF-8 needs no mark, and at the head of a source \
             file it also breaks the SPDX header check",
        ),
        '\u{fff9}'..='\u{fffb}' => ("an interlinear annotation mark", DELETE),
        '\u{fffd}' => (
            "a replacement character",
            "whatever the byte was. This is not a character in the file: it is what \
             decoding produced, so the file is not valid UTF-8 at this point",
        ),
        _ => return None,
    };
    Some(Invisible { name, advice })
}

/// The code point is the part that survives a terminal.
fn describe(c: char) -> String {
    match invisible(c) {
        Some(i) => format!("{} (U+{:04X})", i.name, c as u32),
        None => format!("`{c}` (U+{:04X})", c as u32),
    }
}

/// Naming the replacement spares a guess, and for a dash the guess is a hyphen.
fn replacement_for(c: char) -> &'static str {
    match c {
        '\u{2014}' => {
            "whichever of a comma, a colon, a full stop or parentheses the sentence \
             wants. A hyphen substituted everywhere reads worse than any of them"
        }
        '\u{2013}' => "an ASCII hyphen: a range is `150-250 ms`, `rows 8-14`",
        '\u{2018}' | '\u{2019}' => "the ASCII apostrophe",
        '\u{201c}' | '\u{201d}' => "the ASCII quote character",
        '\u{2026}' => "three full stops, `...`",
        '\u{2212}' => "the ASCII hyphen, which is what a minus is here",
        '\u{3bc}' => "U+00B5, the micro sign, which is the spelling on the exempt list",
        '\u{2022}' => "a `-` list marker in prose; in a layout diagram the exempt U+00B7",
        '\u{a7}' => {
            "the word: `section 4`, which is what it abbreviates. Everything in this \
             repository that cites a section says so in words"
        }
        _ => match invisible(c) {
            Some(i) => i.advice,
            None => {
                "an ASCII spelling. If every ASCII spelling is worse, the character \
                 belongs on the exempt list in this file, and putting it there is a \
                 decision someone takes rather than a character that arrives in a commit"
            }
        },
    }
}

/// Once each; `in_place` is resolved once per file.
fn stray_non_ascii(line: &str, in_place: &[char]) -> Vec<char> {
    let mut out: Vec<char> = Vec::new();
    for c in line.chars() {
        if c.is_ascii() || out.contains(&c) || in_place.contains(&c) {
            continue;
        }
        if !ALLOWED_NON_ASCII.contains(&c) {
            out.push(c);
        }
    }
    out
}

/// Not a full stop: "the phase. 3 of them" is a sentence.
const fn is_label_gap(c: char) -> bool {
    matches!(c, ' ' | '\t' | '-' | '_' | ':' | '#')
}

/// Sliced from `line`, so the report quotes the author; ASCII lowercasing keeps offsets.
fn planning_label<'a>(line: &'a str, rel: &str) -> Option<&'a str> {
    let lower = line.to_ascii_lowercase();
    for word in PLANNING_WORDS {
        if PLANNING_ALLOWED
            .iter()
            .any(|(path, allowed)| allowed == word && rel.starts_with(path))
        {
            continue;
        }
        for (at, _) in lower.match_indices(word) {
            // A word boundary before, so `delegate 3` is not `gate 3`.
            if lower[..at].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
                continue;
            }
            let after_word = at + word.len();
            let plural = if lower[after_word..].starts_with("es") {
                2
            } else {
                usize::from(lower[after_word..].starts_with('s'))
            };
            let rest = &lower[after_word + plural..];
            let digits = rest.trim_start_matches(is_label_gap);
            if digits.starts_with(|c: char| c.is_ascii_digit()) {
                let gap = rest.len() - digits.len();
                let number = digits
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(digits.len());
                return Some(&line[at..after_word + plural + gap + number]);
            }
        }
    }
    None
}

/// `ADR` bare, or with its number in any case, since a lower-case `adr` alone is a name in code.
fn record_citation(line: &str) -> Option<&str> {
    let lower = line.to_ascii_lowercase();
    for (at, _) in lower.match_indices("adr") {
        if line[..at].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let after_word = at + 3;
        let plural = usize::from(lower[after_word..].starts_with('s'));
        let rest = &line[after_word + plural..];
        if rest.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
            continue;
        }
        let digits = rest.trim_start_matches(['-', ' ']);
        let number = if digits.starts_with(|c: char| c.is_ascii_digit()) {
            let gap = rest.len() - digits.len();
            gap + digits
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(digits.len())
        } else {
            0
        };
        if number == 0 && &line[at..after_word] != "ADR" {
            continue;
        }
        return Some(&line[at..after_word + plural + number]);
    }
    None
}

/// A Markdown or text file is all comment.
fn comment_of<'a>(line: &'a str, rel: &str) -> Option<(usize, &'a str)> {
    let ext = Path::new(rel)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let marker = match ext.as_deref() {
        Some("rs") => "//",
        Some("md" | "txt") => return Some((0, line)),
        Some("py" | "sh" | "toml" | "yml" | "yaml") => "#",
        _ if rel.starts_with(".githooks/") => "#",
        _ => return None,
    };
    line.find(marker).map(|at| (at, &line[at..]))
}

fn finding_citation<'a>(line: &'a str, rel: &str) -> Option<&'a str> {
    let (offset, comment) = comment_of(line, rel)?;
    for (at, _) in comment.match_indices('F') {
        if comment[..at].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let rest = &comment[at + 1..];
        let digits = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        if !(2..=3).contains(&digits) {
            continue;
        }
        if rest[digits..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        if comment[..at].trim_end().ends_with("noqa:") {
            continue;
        }
        return Some(&line[offset + at..offset + at + 1 + digits]);
    }
    None
}

/// Reading the tree while the index differs would pass an unstaged fix and fail a line not in
/// the commit.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    WorkingTree,
    Index,
}

fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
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

fn index_paths(root: &Path) -> Result<Vec<String>, String> {
    Ok(nul_separated(&git(root, &["ls-files", "--cached", "-z"])?))
}

/// Only what this commit introduces; CI reads the whole tree.
fn staged_changes(root: &Path) -> Result<Vec<String>, String> {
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

/// The net by its exact path only, so a copy anywhere else is read as text and refused.
fn not_source(rel: &str) -> bool {
    rel == NET_FILE
        || rel
            .split('/')
            .any(|p| SKIP_DIRS.contains(&p) || p == ".DS_Store")
}

/// The files git would show as the tree: tracked or untracked but never ignored, so a table
/// fetched into the tree or a build's output is not read as source. Walked where git cannot answer.
fn working_paths(root: &Path) -> Result<Vec<PathBuf>, String> {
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

/// Separate from [`check_boundary`] because clippy refuses one function that long.
fn scan(rel: &str, text: &str, resolves: &impl Fn(&str) -> bool) -> Vec<(usize, String)> {
    let in_place = in_place_allowances(rel);
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let at = i + 1;
        for token in docs_tokens(line) {
            if !token.is_empty() && token != "docs" && !resolves(token) {
                out.push((at, format!("`{token}` does not exist in this repository")));
            }
        }
        for token in caps_md_tokens(line) {
            if !ROOT_DOCUMENTS.contains(&token) {
                out.push((
                    at,
                    format!("`{token}` is not a document in this repository"),
                ));
            }
        }
        for token in md_paths(line) {
            let named = token.trim_start_matches("./");
            let caps = !caps_md_tokens(token).is_empty();
            let missing = if caps {
                names_a_root_document_elsewhere(rel, named, resolves)
            } else {
                !ROOT_DOCUMENTS.contains(&named) && !resolves(named)
            };
            if missing {
                out.push((at, format!("`{token}` is not a file in this repository")));
            }
        }
        if let Some(home) = home_path(line) {
            out.push((at, format!("contains an absolute `{home}` path")));
        }
        for c in stray_non_ascii(line, &in_place) {
            let reason = if let Some(entry) = in_place_entry(c) {
                format!(
                    "{} is allowed only in {}. Here, write {}",
                    describe(c),
                    entry.allowed_only,
                    replacement_for(c)
                )
            } else {
                format!(
                    "{} is not on the exempt list. Write {}",
                    describe(c),
                    replacement_for(c)
                )
            };
            out.push((at, reason));
        }
        if let Some(label) = planning_label(line, rel) {
            out.push((
                at,
                format!(
                    "the planning label `{label}`. Name the condition instead: \
                     what has to be true, not which numbered step it was"
                ),
            ));
        }
        let spells_the_rule = CITATION_RULE_FILES.contains(&rel);
        if let Some(cite) = record_citation(line).filter(|_| !spells_the_rule) {
            out.push((
                at,
                format!(
                    "the record citation `{cite}`. The record is not in this tree, \
                     so write the reason it gave instead"
                ),
            ));
        }
        if let Some(cite) = finding_citation(line, rel).filter(|_| !spells_the_rule) {
            out.push((
                at,
                format!(
                    "the finding citation `{cite}`. The finding is not in this tree, \
                     so write what it found instead"
                ),
            ));
        }
    }
    out
}

/// A whole-tree read of no file would pass anything, so it is a check that did not run; a staged
/// read of none is an empty or deletion-only commit.
fn read_nothing(source: Source, files: usize) -> bool {
    source == Source::WorkingTree && files == 0
}

/// The one file the scan does not read, because it spells out the shapes it refuses.
const RULES_FILE: &str = "xtask/src/main.rs";

/// A problem's file, line and reason.
type Problem = (String, usize, String);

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
        if rel_str == RULES_FILE {
            continue;
        }
        for (line, reason) in scan(rel_str, text, &resolves) {
            bad.push((rel_str.clone(), line, reason));
        }
    }
    Ok(Some((inputs.len(), bad)))
}

fn check_boundary(source: Source) -> ExitCode {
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
        eprintln!("{path}:{line}: {reason}");
    }
    eprintln!(
        "\ncheck-boundary: {} problem(s) in {read} {what}.",
        bad.len()
    );
    eprintln!("The boundary is one-way, the punctuation is ASCII outside the exempt list in");
    eprintln!("this file, and a deferral names its condition rather than a numbered step.");
    ExitCode::FAILURE
}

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
fn check_changelog() -> ExitCode {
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

// ---------------------------------------------------------------------------
// nps
// ---------------------------------------------------------------------------
//
// The harness scales each clock by `scale_nps / measured`, so a stale `scale_nps`
// plays every game at the wrong clock unnoticed; this measures it when a test is
// created. A tool, not a gate: the figure depends on the machine as much as the code.
//
// It copies OpenBench's shape (`Client/bench.py` `run_benchmark`,
// `Client/worker.py` `determine_scale_factor`):
//
//   * a round is `concurrency` copies at once, and its figure is their mean;
//   * min, max and spread show contention, which the mean hides;
//   * one round per binary, as `sets=1`;
//   * dev before base, so under `BASE` the divisor is the second, warmed figure,
//     and the flat tail of the pairs is the figure to enter.

struct Round {
    mean_nps: u64,
    min_nps: u64,
    max_nps: u64,
    nodes: u64,
}

struct NpsArgs {
    binary: PathBuf,
    concurrency: usize,
    pairs: usize,
    reference: Option<u64>,
}

fn parse_nps_args(args: &[String]) -> Result<NpsArgs, String> {
    let mut out = NpsArgs {
        binary: repo_root()
            .join("target/release")
            .join(format!("cadence{}", std::env::consts::EXE_SUFFIX)),
        concurrency: DEFAULT_CONCURRENCY,
        pairs: DEFAULT_PAIRS,
        reference: None,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || {
            it.next()
                .ok_or_else(|| format!("{a} needs a value"))
                .map(String::as_str)
        };
        match a.as_str() {
            "--binary" => out.binary = PathBuf::from(value()?),
            "--concurrency" => {
                out.concurrency = value()?
                    .parse()
                    .map_err(|_| "--concurrency needs a number".to_string())?;
            }
            "--pairs" => {
                out.pairs = value()?
                    .parse()
                    .map_err(|_| "--pairs needs a number".to_string())?;
            }
            "--reference" => {
                let raw = value()?.replace([',', '_'], "");
                out.reference = Some(
                    raw.parse()
                        .map_err(|_| "--reference needs a number".to_string())?,
                );
            }
            other => return Err(format!("unknown option `{other}`")),
        }
    }
    if out.concurrency == 0 || out.pairs == 0 {
        return Err("--concurrency and --pairs must be at least 1".to_string());
    }
    Ok(out)
}

fn run_round(binary: &Path, copies: usize) -> Result<Round, String> {
    let children: Vec<_> = (0..copies)
        .map(|_| {
            Command::new(binary)
                .arg("bench")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("could not run {}: {e}", binary.display()))
        })
        .collect::<Result<_, _>>()?;

    let mut nps = Vec::with_capacity(copies);
    let mut nodes = Vec::with_capacity(copies);
    for child in children {
        let out = child
            .wait_with_output()
            .map_err(|e| format!("bench did not finish: {e}"))?;
        // A run that failed after printing its last line is still a failed run.
        if !out.status.success() {
            return Err(format!(
                "bench exited with {}: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let last = text
            .lines()
            .last()
            .ok_or_else(|| "bench printed nothing".to_string())?;
        // `<nodes> nodes <nps> nps`, the line CI and OpenBench both parse.
        let f: Vec<&str> = last.split_whitespace().collect();
        if f.len() != 4 || f[1] != "nodes" || f[3] != "nps" {
            return Err(format!(
                "last line is not `<nodes> nodes <nps> nps`: {last:?}"
            ));
        }
        nodes.push(
            f[0].parse::<u64>()
                .map_err(|_| format!("bad node count in {last:?}"))?,
        );
        nps.push(
            f[2].parse::<u64>()
                .map_err(|_| format!("bad nps in {last:?}"))?,
        );
    }
    if nodes.windows(2).any(|w| w[0] != w[1]) {
        return Err(format!(
            "the copies of one round disagreed on the node count ({nodes:?}); \
             the harness refuses a workload for this with `Non-Deterministic Benches`"
        ));
    }
    let mean_nps = nps.iter().sum::<u64>() / copies as u64;
    let min_nps = *nps.iter().min().expect("copies is at least one");
    let max_nps = *nps.iter().max().expect("copies is at least one");
    Ok(Round {
        mean_nps,
        min_nps,
        max_nps,
        nodes: nodes[0],
    })
}

#[expect(
    clippy::cast_precision_loss,
    reason = "nps spread is displayed, and decides nothing here"
)]
fn round_spread_percent(round: &Round) -> f64 {
    if round.mean_nps == 0 {
        return 0.0;
    }
    100.0 * (round.max_nps - round.min_nps) as f64 / round.mean_nps as f64
}

fn print_preamble(args: &NpsArgs) {
    println!(
        "{} copies at once, {} pairs, the shape the OpenBench worker measures in:",
        args.concurrency, args.pairs
    );
    println!("OpenBench uses the mean within one concurrent round.");
    println!(
        "Across pairs, the flat warm tail supplies scale_nps; the aggregate mean is descriptive."
    );
    println!("Min, max and spread within a round expose contention for the concurrency choice.");
    println!("One round per binary, dev first and base second; under `scale_method = BASE`");
    println!("each candidate is the second round's mean.\n");
    println!(
        "{:>5}  {:<13}  {:>10}  {:>10}  {:>10}  {:>7}   nodes",
        "pair", "round", "mean", "min", "max", "spread"
    );
}

#[expect(
    clippy::cast_precision_loss,
    reason = "nps is displayed, and decides nothing here"
)]
fn print_round_row(pair: usize, label: &str, round: &Round, spread: f64) {
    println!(
        "{pair:>5}  {label:<13}  {:>9.3} M  {:>9.3} M  {:>9.3} M  {spread:>6.1}%   {}",
        round.mean_nps as f64 / 1e6,
        round.min_nps as f64 / 1e6,
        round.max_nps as f64 / 1e6,
        round.nodes
    );
}

#[expect(
    clippy::cast_precision_loss,
    reason = "nps and time controls are displayed, and decide nothing here"
)]
fn nps(args: &[String]) -> ExitCode {
    let args = match parse_nps_args(args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("xtask nps: {e}");
            usage();
            return ExitCode::FAILURE;
        }
    };
    if !args.binary.is_file() {
        eprintln!("xtask nps: {} does not exist.", args.binary.display());
        eprintln!();
        eprintln!("The figure is a property of the release profile, so build it first:");
        eprintln!("    cargo build --release -p cadence-engine");
        eprintln!("or point this at the binary the scaling will divide by, which for a");
        eprintln!("test against an earlier version is that version's own build:");
        eprintln!("    cargo xtask nps --binary <path to that build>/cadence");
        return ExitCode::FAILURE;
    }

    print_preamble(&args);

    let mut divisors = Vec::with_capacity(args.pairs);
    let mut copy_spreads = Vec::with_capacity(args.pairs * 2);
    // Across rounds as well as within, because the closing line claims both.
    let mut nodes: Option<u64> = None;
    for pair in 1..=args.pairs {
        let round = || match run_round(&args.binary, args.concurrency) {
            Ok(r) => Some(r),
            Err(e) => {
                eprintln!("\nxtask nps: {e}");
                None
            }
        };
        let (Some(first), Some(second)) = (round(), round()) else {
            return ExitCode::FAILURE;
        };
        for seen in [first.nodes, second.nodes] {
            match nodes {
                None => nodes = Some(seen),
                Some(n) if n == seen => {}
                Some(n) => {
                    eprintln!(
                        "\nxtask nps: rounds disagreed on the node count ({n} then {seen}). \
                         The same binary must count the same nodes every time; this is a \
                         determinism fault, not a slow machine."
                    );
                    return ExitCode::FAILURE;
                }
            }
        }
        divisors.push(second.mean_nps);
        let first_spread = round_spread_percent(&first);
        let second_spread = round_spread_percent(&second);
        copy_spreads.extend([first_spread, second_spread]);
        print_round_row(pair, "first", &first, first_spread);
        print_round_row(pair, "second (BASE)", &second, second_spread);
    }

    let mut sorted = divisors.clone();
    sorted.sort_unstable();
    let mean = divisors.iter().sum::<u64>() / divisors.len() as u64;
    let mid = sorted.len() / 2;
    let median = if sorted.len() % 2 == 0 {
        u64::midpoint(sorted[mid - 1], sorted[mid])
    } else {
        sorted[mid]
    };
    let (lo, hi) = (sorted[0], sorted[sorted.len() - 1]);

    let nodes = nodes.unwrap_or_default();
    println!(
        "\n{} nodes, in every copy of every round, from {}",
        nodes,
        args.binary.display()
    );
    println!(
        "BASE-round summary over {} pairs: mean {:.2} M, median {:.2} M, range {:.2}-{:.2} M",
        args.pairs,
        mean as f64 / 1e6,
        median as f64 / 1e6,
        lo as f64 / 1e6,
        hi as f64 / 1e6
    );
    let worst_copy_spread = copy_spreads.into_iter().fold(0.0_f64, f64::max);
    println!(
        "Concurrency: worst min-to-max spread within the {} rounds: {:.1}%",
        args.pairs * 2,
        worst_copy_spread
    );
    println!("\n  scale_nps selection:");
    println!(
        "  Enter the flat tail of the BASE rows: the last few pair means agreeing to about\n  \
         one per cent. Do not enter the aggregate mean above if the sequence is still\n  \
         falling; cold rows read high and would deliver a longer clock than nominal. If\n  \
         the tail has not flattened, run more pairs. Record the selected tail figure,\n  \
         binary and machine in the SPRT record."
    );

    if let Some(reference) = args.reference {
        report_against_reference(reference, mean, lo, hi);
    }
    ExitCode::SUCCESS
}

#[expect(
    clippy::cast_precision_loss,
    reason = "nps and time controls are displayed, and decide nothing here"
)]
fn report_against_reference(reference: u64, mean: u64, lo: u64, hi: u64) {
    println!("\nAgainst a reference of {reference}:");
    let factor = |m: u64| reference as f64 / m as f64;
    println!(
        "  factor {:.3} to {:.3} across the pairs measured",
        factor(hi),
        factor(lo)
    );
    let f = factor(mean);
    for (base, inc) in [(8.0_f64, 0.08_f64), (40.0, 0.4)] {
        println!(
            "  a nominal {base:>4.1}+{inc:<4.2} is delivered as {:>6.2}+{:.3}",
            base * f,
            inc * f
        );
    }
    if !(0.95..=1.05).contains(&f) {
        println!(
            "\n  That reference is {:.0}% away from what this binary measures on this\n  \
             machine, so a test carrying it plays at the clock above rather than the\n  \
             nominal one. Whether that matters depends on where the figure came from:\n  \
             a stored Test.scale_nps is what the worker really divided by, while the\n  \
             engine config's nps is only the pre-fill a browser offers.",
            (f - 1.0).abs() * 100.0
        );
    }
}

/// `core.hooksPath`, not copies, so an edited hook takes effect at once. Hooks are not cloned.
fn install_hooks() -> ExitCode {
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

#[cfg(test)]
mod tests {
    use super::*;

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

    /// `cargo test --workspace` does not reach this crate; CI runs these from its own manifest.
    const NOT_ALLOWED: &str = "core/src/lib.rs";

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

    /// In a worktree `.git` is a file holding an absolute path.
    #[test]
    fn a_whole_tree_read_of_no_file_is_refused_and_an_empty_commit_is_not() {
        assert!(read_nothing(Source::WorkingTree, 0));
        assert!(!read_nothing(Source::WorkingTree, 1));
        assert!(!read_nothing(Source::Index, 0));
    }

    #[test]
    fn a_worktrees_dot_git_file_is_not_collected() {
        let dir = std::env::temp_dir().join(format!("cadence-xtask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a directory to walk");
        std::fs::write(
            dir.join(".git"),
            "gitdir: /Users/someone/git/clone/.git/worktrees/w\n",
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
    fn the_exempt_list_is_a_list_of_non_ascii_characters_once_each() {
        for c in ALLOWED_NON_ASCII {
            assert!(!c.is_ascii(), "{c} is ASCII and does not belong here");
            assert_eq!(
                ALLOWED_NON_ASCII.iter().filter(|o| *o == c).count(),
                1,
                "{c} is listed twice"
            );
        }
    }

    /// A character on both lists would make its paths dead text.
    #[test]
    fn a_character_is_allowed_everywhere_or_in_named_places_and_not_both() {
        for entry in ALLOWED_IN_PLACE {
            assert!(!entry.c.is_ascii(), "{} is ASCII", entry.c);
            assert!(
                !ALLOWED_NON_ASCII.contains(&entry.c),
                "{} is on both lists, so its paths decide nothing",
                entry.c
            );
            assert!(
                !entry.paths.is_empty(),
                "{} is allowed in no place, which is a ban written as an exception",
                entry.c
            );
            assert!(!entry.allowed_only.is_empty(), "{} says nowhere", entry.c);
            assert_eq!(
                ALLOWED_IN_PLACE.iter().filter(|o| o.c == entry.c).count(),
                1,
                "{} has two rows, and only the first would be read",
                entry.c
            );
        }
    }

    #[test]
    fn exempt_notation_passes_and_typography_does_not() {
        let notation: String = ALLOWED_NON_ASCII.iter().collect();
        assert_eq!(stray_non_ascii(&notation, &[]), [] as [char; 0]);
        // The usual arrivals, and Greek mu.
        for bad in [
            "a dash \u{2014}",
            "a \u{201c}quote\u{201d}",
            "an ellipsis\u{2026}",
            "12 \u{3bc}s",
        ] {
            assert!(!stray_non_ascii(bad, &[]).is_empty(), "{bad} passed");
        }
    }

    /// Over the paths that used to admit something, so it says something once a row exists.
    #[test]
    fn an_empty_table_admits_nothing_anywhere() {
        let retired = ["\u{a7}", "\u{2014}"];
        for path in [
            "docs/testing/perft.md",
            "core/tests/support/mod.rs",
            "engine/tests/support/mod.rs",
            "tests/fixtures/perft-corpus.txt",
            "core/src/movegen.rs",
            "README.md",
        ] {
            assert!(
                in_place_allowances(path).is_empty(),
                "{path} allows something"
            );
            for c in retired {
                assert_eq!(
                    stray_non_ascii(c, &in_place_allowances(path)),
                    vec![c.chars().next().expect("one char")],
                    "{c} passed in {path}"
                );
            }
        }
    }

    /// The refused name is invented: a real one would inventory what is withheld.
    #[test]
    fn root_documents_pass_and_other_capitals_md_do_not() {
        for name in ROOT_DOCUMENTS {
            let out = scan("README.md", &format!("See {name} for more."), &|_| true);
            assert!(out.is_empty(), "{name}: {out:?}");
        }
        let out = scan("README.md", "See NOTES_X.md for more.", &|_| true);
        assert_eq!(out.len(), 1, "{out:?}");
        assert!(out[0].1.contains("is not a document"), "{}", out[0].1);
    }

    /// The report's advice is what makes refusing the sign no loss.
    #[test]
    fn the_citation_sign_is_now_refused_everywhere_and_told_to_be_a_word() {
        for path in ["core/src/movegen.rs", "docs/testing/perft.md"] {
            let out = scan(path, "// \u{a7}4 has the DFRC arrays", &|_| true);
            assert_eq!(out.len(), 1, "{path}");
            assert!(
                out[0].1.contains("is not on the exempt list"),
                "{}",
                out[0].1
            );
            assert!(out[0].1.contains("section 4"), "{}", out[0].1);
        }
    }

    #[test]
    fn every_invisible_that_actually_arrives_is_named() {
        for (c, expected) in [
            ('\u{a0}', "no-break space"),
            ('\u{ad}', "soft hyphen"),
            ('\u{200b}', "zero-width space"),
            ('\u{200c}', "zero-width non-joiner"),
            ('\u{200d}', "zero-width joiner"),
            ('\u{2060}', "word joiner"),
            ('\u{feff}', "byte-order mark"),
            ('\u{202e}', "bidirectional override"),
            ('\u{2066}', "bidirectional override"),
            ('\u{2009}', "typographic space"),
            ('\u{2028}', "line separator"),
            ('\u{fffd}', "replacement character"),
        ] {
            let named = invisible(c).unwrap_or_else(|| panic!("U+{:04X} unnamed", c as u32));
            assert!(named.name.contains(expected), "U+{:04X}", c as u32);
            // Named, not quoted: an author cannot see the character itself.
            let shown = describe(c);
            assert!(shown.contains(expected) && !shown.contains('`'), "{shown}");
            assert!(shown.contains(&format!("U+{:04X}", c as u32)), "{shown}");
        }
    }

    #[test]
    fn an_invisible_character_is_told_to_go_and_a_visible_one_to_be_replaced() {
        // Standing in for nothing: delete it.
        for c in ['\u{200b}', '\u{200d}', '\u{ad}', '\u{2060}'] {
            assert!(replacement_for(c).starts_with("nothing: delete it"));
        }
        // Standing in for a space: write the space.
        assert!(replacement_for('\u{a0}').starts_with("an ordinary space"));
        // Visible, so an ASCII spelling is the right ask, and it is quoted.
        assert!(describe('\u{201c}').contains('`'));
        assert!(replacement_for('\u{201c}').contains("ASCII quote"));
        assert!(describe('\u{2014}').contains('`'));
    }

    /// An allowed character with no glyph would say nothing.
    #[test]
    fn nothing_on_either_allowed_list_is_invisible() {
        for c in ALLOWED_NON_ASCII {
            assert!(
                invisible(*c).is_none(),
                "U+{:04X} is exempt and invisible",
                *c as u32
            );
        }
        for entry in ALLOWED_IN_PLACE {
            assert!(
                invisible(entry.c).is_none(),
                "{} is allowed and invisible",
                entry.c
            );
        }
    }

    #[test]
    fn one_report_per_character_however_often_it_appears() {
        assert_eq!(stray_non_ascii("\u{201c}a\u{201c}b\u{201c}", &[]).len(), 1);
    }

    #[test]
    fn planning_labels_are_caught_in_the_forms_they_are_written_in() {
        for line in [
            "// Phase 3: add gives_check()",
            "fn phase1_perft_startpos() {}",
            "// item 8 owns the bound",
            "// gate 4",
            "// checkpoint-2",
            "// milestone_2",
            "// batch #7",
            "// tasks 9",
            "// Review 2026-08-25 finding 2.3",
            "// batches 3",
        ] {
            assert!(planning_label(line, NOT_ALLOWED).is_some(), "{line} passed");
        }
    }

    #[test]
    fn record_citations_are_caught_in_the_forms_they_are_written_in() {
        for (line, cite) in [
            (
                "// Below the null move, which is ADR-0008's order",
                "ADR-0008",
            ),
            ("// as ADR 3 says", "ADR 3"),
            ("/// ADR0010 is the ruling", "ADR0010"),
            ("// the ADRs agree on this", "ADRs"),
            ("the reasoning is the one ADR-0002 asks for", "ADR-0002"),
            ("// as adr-0008 orders it", "adr-0008"),
            ("// Adr 3", "Adr 3"),
        ] {
            assert_eq!(record_citation(line), Some(cite), "{line}");
        }
    }

    #[test]
    fn words_that_contain_the_letters_are_not_record_citations() {
        for line in [
            "// a quadratic term",
            "let adr = 1;",
            "// ADRESS is not a word this tree uses",
            "// MADR is not a citation either",
        ] {
            assert_eq!(record_citation(line), None, "{line}");
        }
    }

    #[test]
    fn finding_citations_are_caught_in_the_comments_they_are_written_in() {
        for (rel, line, cite) in [
            (
                "engine/tests/tune.rs",
                "/// that can be gated here, and F916 carries it.",
                "F916",
            ),
            ("engine/src/x.rs", "let a = 1; // see F942", "F942"),
            ("tools/x.py", "x = 1  # F910 has the instance", "F910"),
            (
                ".githooks/commit-msg",
                "# F951 is why this is resolved from git",
                "F951",
            ),
            ("README.md", "as F960 records", "F960"),
        ] {
            assert_eq!(finding_citation(line, rel), Some(cite), "{rel}: {line}");
        }
    }

    #[test]
    fn squares_lint_codes_and_code_are_not_finding_citations() {
        for (rel, line) in [
            // Squares are one digit.
            (
                "core/src/types.rs",
                "    A1 = 0, B1 = 1, C1 = 2, D1 = 3, E1 = 4, F1 = 5,",
            ),
            (
                "core/tests/a.rs",
                "assert_eq!(b.attackers_to(Square::F5, occ), x); // F5 is a square",
            ),
            // A lint code.
            (
                "openbench/overlay/CadenceSite/settings.py",
                "from OpenSite.settings import *  # noqa: F403",
            ),
            // Code, and a hex constant, are not comments.
            ("engine/src/x.rs", "let f = Square::F906;"),
            ("engine/src/x.rs", "// the mask is 0xF16"),
            // A file whose comments this check cannot find.
            ("engine/bench_positions.txt.json", "F916"),
        ] {
            assert_eq!(finding_citation(line, rel), None, "{rel}: {line}");
        }
    }

    #[test]
    fn a_planted_citation_fails_the_scan_beside_the_other_rules() {
        let out = scan(
            "engine/src/search/node.rs",
            "// Below the null move, which is ADR-0008's order.\n// F916 carries it.\n",
            &|_| true,
        );
        assert_eq!(out.len(), 2, "{out:?}");
        assert!(out[0].1.contains("ADR-0008"), "{out:?}");
        assert!(out[1].1.contains("F916"), "{out:?}");
    }

    #[test]
    fn the_message_gate_may_spell_the_citation_rules_and_nothing_else() {
        let gate = scan(
            ".githooks/check-message-metadata",
            "# ADR and F916 are refused\n",
            &|_| true,
        );
        assert!(gate.is_empty(), "{gate:?}");
        let other = scan(
            ".githooks/commit-msg",
            "# ADR and F916 are refused\n",
            &|_| true,
        );
        assert_eq!(other.len(), 2, "{other:?}");
    }

    #[test]
    fn the_report_quotes_what_the_author_wrote() {
        assert_eq!(
            planning_label("// Phase 3: add x", NOT_ALLOWED),
            Some("Phase 3")
        );
        assert_eq!(
            planning_label("// tasks 9 remain", NOT_ALLOWED),
            Some("tasks 9")
        );
        assert_eq!(
            planning_label("fn phase1_x() {}", NOT_ALLOWED),
            Some("phase1")
        );
    }

    #[test]
    fn ordinary_prose_and_this_tree_s_own_vocabulary_pass() {
        for line in [
            // The word boundary: both of these end in `gate`.
            "// delegate 3 things",
            "// aggregate 5 rows",
            // `gate` is this tree's commonest test noun.
            "//! The gate for `features`: the train/play contract, stated as data.",
            "// the sign-off gate is recorded against these two values",
            // Why `step` is not searched at all.
            "// Step 2: the side to move is in the key",
            // A planning noun with no number: invisible, and stated as such.
            "// the next phase, once something reads it",
            "// the review said so",
            "// revisit when the TT lands",
        ] {
            assert_eq!(
                planning_label(line, NOT_ALLOWED),
                None,
                "{line} was flagged"
            );
        }
    }

    #[test]
    fn the_tapered_evaluation_owns_the_word_phase_in_its_own_two_files() {
        let line = r#"assert!(ending >= 200, "only {ending} positions at phase 0");"#;
        assert!(planning_label(line, NOT_ALLOWED).is_some());
        assert_eq!(planning_label(line, "engine/tests/eval.rs"), None);
        assert_eq!(planning_label(line, "engine/src/eval.rs"), None);
        // The exemption is per word, not per file: the file is still checked.
        assert!(planning_label("// item 8", "engine/src/eval.rs").is_some());
    }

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
    fn a_docs_path_is_read_to_its_end_and_only_when_rooted_here() {
        assert_eq!(
            docs_tokens("see docs/testing/perft.md."),
            ["docs/testing/perft.md"]
        );
        assert_eq!(docs_tokens("cadence/docs/x and docs/"), ["docs/x", "docs"]);
        assert_eq!(docs_tokens("xyzdocs/a my-docs/b"), [] as [&str; 0]);
    }

    #[test]
    fn a_markdown_name_in_any_case_must_be_a_file_here() {
        assert_eq!(
            md_paths("see docs/testing/perft.md, notes.md and a.mdx."),
            ["docs/testing/perft.md", "notes.md"]
        );
        let resolves = |t: &str| t == "docs/testing/perft.md";
        for (line, refused) in [
            ("docs/testing/perft.md", false),
            ("README.md", false),
            ("./CHANGELOG.md", false),
            ("Plan.md", true),
            ("notes.md", true),
            ("docs/Findings.md", true),
        ] {
            let found = scan("x.rs", line, &resolves)
                .iter()
                .any(|(_, r)| r.contains("is not a file"));
            assert_eq!(found, refused, "{line}");
        }
    }

    #[test]
    fn a_home_directory_is_refused_on_every_platform() {
        for line in [
            "/Users/someone/x",
            "/home/someone/x",
            "C:\\Users\\someone",
            "c:\\users\\someone",
        ] {
            assert!(home_path(line).is_some(), "{line}");
        }
        for line in ["/usr/local/bin", "the users' home", "~/git/cadence"] {
            assert_eq!(home_path(line), None, "{line}");
        }
    }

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

    fn rel_of(root: &Path, path: &Path) -> String {
        let rel = path.strip_prefix(root).expect("a path under the root");
        rel.to_string_lossy().replace('\\', "/")
    }

    /// Each of the checker's own files with a refused name planted in it, in a scratch tree: the
    /// check refuses it in every file but the rules, so only what spells the rules out goes unread.
    #[test]
    fn a_name_planted_in_any_checker_file_but_the_rules_is_refused() {
        let scratch = std::env::temp_dir().join(format!("xtask-planted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(scratch.join("xtask/src")).unwrap();
        let planted = ["// See NOTES", "_X.md for more.\n"].concat();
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

    #[test]
    fn a_path_is_folded_inside_the_tree_or_not_at_all() {
        assert_eq!(within_tree("", "README.md").as_deref(), Some("README.md"));
        assert_eq!(within_tree("", "./a//b/../c.md").as_deref(), Some("a/c.md"));
        assert_eq!(
            within_tree("engine/tests", "../../README.md").as_deref(),
            Some("README.md")
        );
        assert_eq!(within_tree("engine/tests", "../../../README.md"), None);
        assert_eq!(within_tree("", "../beside/README.md"), None);
    }

    /// The tree beside this one is invented: a real one would inventory what is withheld.
    #[test]
    fn a_root_document_named_under_a_directory_must_be_a_file_here() {
        let resolves = |t: &str| t == "README.md" || t == "docs/README.md";
        for (rel, line, refused) in [
            ("x.rs", "README.md", false),
            ("x.rs", "./README.md", false),
            ("x.rs", "docs/README.md", false),
            ("engine/tests/readme.rs", "../../README.md", false),
            ("docs/testing/x.rs", "../README.md", false),
            ("x.rs", "beside/README.md", true),
            ("x.rs", "../beside/README.md", true),
            ("x.rs", "beside/CHANGELOG.md", true),
            ("engine/tests/readme.rs", "../../../beside/README.md", true),
            ("engine/tests/readme.rs", "../../../README.md", true),
        ] {
            let found = scan(rel, line, &resolves)
                .iter()
                .any(|(_, r)| r.contains("is not a file"));
            assert_eq!(found, refused, "{line} cited from {rel}");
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

    /// Runs a hook on a message from the repository's root, as git does, and says if it passed.
    #[cfg(unix)]
    fn hook_passes(hook: &str, message: &str) -> bool {
        hook_passes_at(hook, message, &repo_root(), None)
    }

    /// The same from `dir`, naming the commit as CI does for a stored message. Each call writes its
    /// own file, since the tests that call it run at once in one process.
    #[cfg(unix)]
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

    /// The message hook and the file check spell one rule twice, so the hook's pattern is held to
    /// this file's words and to the characters it lets stand between a word and its number.
    #[test]
    fn the_hook_s_planning_pattern_is_this_file_s_word_list() {
        let hook = std::fs::read_to_string(repo_root().join(".githooks/commit-msg"))
            .expect("read the commit-msg hook");
        let pattern = hook
            .lines()
            .find(|line| line.starts_with("LABEL='"))
            .expect("the hook's planning pattern");
        let words = PLANNING_WORDS.join("|");
        assert!(pattern.contains(&format!("({words})(s|es)?")), "{pattern}");
        assert!(pattern.contains("[[:blank:]_:#-]*[0-9]"), "{pattern}");
        let gaps: String = (0..128_u8)
            .map(char::from)
            .filter(|&c| is_label_gap(c))
            .collect();
        assert_eq!(gaps, "\t #-:_", "the hook's class is a blank and `_:#-`");
    }

    /// A tab between the word and its number is a label to both readers of the rule.
    #[cfg(unix)]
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
    #[cfg(unix)]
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
    #[cfg(unix)]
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
    #[cfg(unix)]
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
    #[cfg(unix)]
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

    #[cfg(unix)]
    fn set_mtime(path: &Path, when: std::time::SystemTime) {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(when).unwrap();
    }

    /// A fixup is exempt only where it is written, before the rebase that folds it, so a merge
    /// without autosquash cannot land one that CI did not read.
    #[cfg(unix)]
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

    /// GitHub's merge puts the title on line 3, where it reads as a subject and not a trailer.
    #[cfg(unix)]
    #[test]
    fn a_pull_request_title_shaped_word_colon_is_not_a_trailer() {
        let merge = "Merge pull request #12 from someone/branch\n\nSearch: null-move pruning\n";
        assert!(hook_passes("check-message-metadata", merge));
        let body = "Change the search\n\nSearch: null-move pruning\n";
        assert!(!hook_passes("check-message-metadata", body));
    }
}
