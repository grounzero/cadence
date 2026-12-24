// SPDX-License-Identifier: GPL-3.0-or-later

//! The rules of `check-boundary`, and the scan that applies them to one file. The scan does not
//! read this file, because it spells out what the rules refuse.

use std::path::Path;

// What the rules refuse is described by patterns and never by exact names, because a list of names
// here would show what is kept private:
//
// - a `docs/...` path must exist;
// - a capitalised `NAME.md` must be one of [`ROOT_DOCUMENTS`], and any other `.md` path must exist;
// - a `.md` file must be on [`PUBLIC_MARKDOWN`];
// - no absolute path of a home directory, [`HOME_PATHS`];
// - only ASCII, apart from [`ALLOWED_NON_ASCII`] and [`ALLOWED_IN_PLACE`];
// - no planning word with a number, [`PLANNING_WORDS`];
// - no first-person plural in a Markdown file, [`FIRST_PERSON`];
// - no `ADR` citation;
// - no `F` with two or three digits in a comment, apart from a `noqa:` code.
//
// They cannot see a wrong use of an allowed character, a hyphen that stands in for a dash, or a
// reference to a plan with no number.

/// A character that is allowed only in some places.
struct InPlace {
    c: char,
    /// Each is a prefix, so that a directory works too.
    paths: &'static [&'static str],
    /// Completes the sentence "allowed only in ..." in the report.
    allowed_only: &'static str,
}

/// Empty now. Add a row only for a character whose every ASCII spelling is worse.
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

/// Notation, and the only non-ASCII characters allowed anywhere. The micro sign is on the list, but
/// Greek mu, which looks the same, is not.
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

/// A numbered step of a plan means nothing to a reader without the plan. The word `step` is not
/// searched for, because a loop has steps too.
pub(crate) const PLANNING_WORDS: &[&str] = &[
    "phase",
    "item",
    "gate",
    "task",
    "batch",
    "milestone",
    "checkpoint",
    "review",
];

/// The evaluation gives the game a numbered phase, so these files may use the word. A plan's phase
/// named in one of them is therefore not caught.
const PLANNING_ALLOWED: &[(&str, &str)] = &[
    ("engine/src/eval.rs", "phase"),
    ("engine/tests/eval.rs", "phase"),
];

/// This hook has to spell the citation rules out to enforce them. Every other rule still reads it.
const CITATION_RULE_FILES: &[&str] = &[".githooks/check-message-metadata"];

/// The paths of [`PUBLIC_MARKDOWN`] at the root, which are the only capitalised names that prose
/// may cite.
const ROOT_DOCUMENTS: &[&str] = &["README.md", "CHANGELOG.md", "CONTRIBUTING.md"];

/// Every Markdown file the tree may hold. Adding a path publishes a document, so change the list
/// only to publish that document.
pub(crate) const PUBLIC_MARKDOWN: &[&str] = &[
    "README.md",
    "CHANGELOG.md",
    "CONTRIBUTING.md",
    "docs/testing/perft.md",
    "docs/calibration/strength.md",
];

fn is_markdown(rel: &str) -> bool {
    Path::new(rel)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("md"))
}

pub(crate) fn unlisted_markdown(rel: &str) -> bool {
    is_markdown(rel) && !PUBLIC_MARKDOWN.contains(&rel)
}

/// Words that a public document or message may not use for its authors. Code is not checked for
/// them, because there they name the side to move.
pub(crate) const FIRST_PERSON: &[&str] = &["we", "us", "our", "ours", "ourselves"];

/// Compared whole, because `let` alone is an ordinary verb.
pub(crate) const LET_US: &str = "let's";

const fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Returns the first such word as it was written, with any contraction it carries. A word alone
/// between double quotes or backquotes is being named and not used, so it passes, and so does `US`.
pub(crate) fn first_person(line: &str) -> Option<&str> {
    let mut from = 0;
    while let Some(offset) = line[from..].find(is_word_char) {
        let start = from + offset;
        let word = line[start..]
            .find(|c: char| !is_word_char(c))
            .map_or(line.len(), |n| start + n);
        // An apostrophe with letters after it joins a contraction to its word.
        let tail = line[word..].strip_prefix('\'').map_or(0, |rest| {
            rest.find(|c: char| !c.is_ascii_alphabetic())
                .unwrap_or(rest.len())
        });
        let end = if tail > 0 { word + 1 + tail } else { word };
        from = end;
        let (stem, token) = (&line[start..word], &line[start..end]);
        let named = FIRST_PERSON.contains(&stem.to_ascii_lowercase().as_str())
            || token.eq_ignore_ascii_case(LET_US);
        let before = line[..start].chars().next_back();
        let quoted = matches!(before, Some('"' | '`')) && before == line[end..].chars().next();
        if named && stem != "US" && !quoted {
            return Some(token);
        }
    }
    None
}

fn authors_voice(line: &str, rel: &str) -> Option<String> {
    if !is_markdown(rel) {
        return None;
    }
    let word = first_person(line)?;
    Some(format!(
        "the first-person plural `{word}`. Name who acts (the project, the maintainer, \
         Cadence) or write the sentence without a person"
    ))
}

/// Where home directories are kept on each platform, compared without case.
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

/// Punctuation that ends a sentence is trimmed off the path.
fn docs_tokens(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for (start, _) in line.match_indices("docs/") {
        // `cadence/docs/` counts as this tree's own, but `xyzdocs/` is another name.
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

/// Returns each name that ends in a lower-case `.md`, with the path written before it, so that one
/// which names no file here is caught. The name itself may be in any case.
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

/// Returns `None` if the path climbs out of the tree.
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

/// A root document's name after a directory may mean a file in another repository beside this one.
/// It passes only if it is a file here, seen from the root or from the directory of `rel`, the file
/// that cites it.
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

/// An invisible character is reported by its name, because quoting it would show nothing.
struct Invisible {
    name: &'static str,
    advice: &'static str,
}

const DELETE: &str = "nothing: delete it. It is invisible and stands in for nothing, \
                      so there is no ASCII spelling to find";

const PLAIN_SPACE: &str = "an ordinary space. This one is invisible and is not one, \
                           which is why it survived being read";

/// Listed by hand, because the standard library has no Unicode categories and this crate takes no
/// dependency.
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

/// Gives the code point too, because a terminal may not show the character.
fn describe(c: char) -> String {
    match invisible(c) {
        Some(i) => format!("{} (U+{:04X})", i.name, c as u32),
        None => format!("`{c}` (U+{:04X})", c as u32),
    }
}

/// Naming the replacement saves the author a guess, which for a dash would be a hyphen.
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

/// Returns each character once, however often the line holds it.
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

/// A full stop is not one, because "the phase. 3 of them" is a sentence.
const fn is_label_gap(c: char) -> bool {
    matches!(c, ' ' | '\t' | '-' | '_' | ':' | '#')
}

/// Returns a part of `line` itself, so that the report quotes the author. Lower-casing only ASCII
/// keeps every offset the same.
pub(crate) fn planning_label<'a>(line: &'a str, rel: &str) -> Option<&'a str> {
    let lower = line.to_ascii_lowercase();
    for word in PLANNING_WORDS {
        if PLANNING_ALLOWED
            .iter()
            .any(|(path, allowed)| allowed == word && rel.starts_with(path))
        {
            continue;
        }
        for (at, _) in lower.match_indices(word) {
            // The word must begin here, so that `delegate 3` is not read as `gate 3`.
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

/// Finds `ADR` alone, or with a number in any case. A lower-case `adr` with no number is a name in
/// code.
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

/// Every line of a Markdown or text file counts as comment.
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

pub(crate) fn scan(
    rel: &str,
    text: &str,
    resolves: &impl Fn(&str) -> bool,
) -> Vec<(usize, String)> {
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
        if let Some(reason) = authors_voice(line, rel) {
            out.push((at, reason));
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

/// A path that no rule makes an exception for.
#[cfg(test)]
pub(crate) const NOT_ALLOWED: &str = "core/src/lib.rs";

#[cfg(test)]
mod tests {
    use super::NOT_ALLOWED;
    use crate::repo_root;
    use crate::rules::{
        ALLOWED_IN_PLACE, ALLOWED_NON_ASCII, FIRST_PERSON, LET_US, PLANNING_WORDS, PUBLIC_MARKDOWN,
        ROOT_DOCUMENTS, describe, docs_tokens, finding_citation, first_person, home_path,
        in_place_allowances, invisible, is_label_gap, md_paths, planning_label, record_citation,
        replacement_for, scan, stray_non_ascii, unlisted_markdown, within_tree,
    };

    #[test]
    fn root_documents_are_the_public_markdown_at_the_root() {
        let at_root: Vec<&str> = PUBLIC_MARKDOWN
            .iter()
            .copied()
            .filter(|path| !path.contains('/'))
            .collect();
        assert_eq!(ROOT_DOCUMENTS, at_root.as_slice());
    }

    /// Paths are compared exactly, so a listed name elsewhere or in another case is refused.
    #[test]
    fn only_the_listed_markdown_paths_pass() {
        for path in PUBLIC_MARKDOWN {
            assert!(!unlisted_markdown(path), "{path}");
        }
        for path in [
            "notes.md",
            "readme.md",
            "Readme.MD",
            "engine/README.md",
            "docs/testing/PERFT.md",
            "docs/plan.md",
        ] {
            assert!(unlisted_markdown(path), "{path}");
        }
        for path in [
            "core/src/lib.rs",
            "docs/testing/perft.txt",
            "md",
            "notes.mdx",
        ] {
            assert!(!unlisted_markdown(path), "{path}");
        }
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

    /// A character on both lists would be allowed everywhere, and the places named for it would
    /// mean nothing.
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
        // The characters that most often arrive by accident, and Greek mu.
        for bad in [
            "a dash \u{2014}",
            "a \u{201c}quote\u{201d}",
            "an ellipsis\u{2026}",
            "12 \u{3bc}s",
        ] {
            assert!(!stray_non_ascii(bad, &[]).is_empty(), "{bad} passed");
        }
    }

    /// The table is empty, so no path may allow anything. Adding a row for one of these paths must
    /// fail here.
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

    /// The refused name is made up, because a real one would show what is kept private.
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

    /// The report must say what to write in place of the sign.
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
            // An author cannot see the character itself, so it is named and not quoted.
            let shown = describe(c);
            assert!(shown.contains(expected) && !shown.contains('`'), "{shown}");
            assert!(shown.contains(&format!("U+{:04X}", c as u32)), "{shown}");
        }
    }

    #[test]
    fn an_invisible_character_is_told_to_go_and_a_visible_one_to_be_replaced() {
        // These stand in for nothing, so the advice is to delete them.
        for c in ['\u{200b}', '\u{200d}', '\u{ad}', '\u{2060}'] {
            assert!(replacement_for(c).starts_with("nothing: delete it"));
        }
        // This one stands in for a space, so the advice is to write a space.
        assert!(replacement_for('\u{a0}').starts_with("an ordinary space"));
        // These can be seen, so each is quoted and given an ASCII spelling.
        assert!(describe('\u{201c}').contains('`'));
        assert!(replacement_for('\u{201c}').contains("ASCII quote"));
        assert!(describe('\u{2014}').contains('`'));
    }

    /// An invisible character on a list would pass with no one seeing it.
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
            // A square has only one digit.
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
            // The first is code, and the second is a hex constant.
            ("engine/src/x.rs", "let f = Square::F906;"),
            ("engine/src/x.rs", "// the mask is 0xF16"),
            // The check does not know how this file marks a comment.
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
            // Both words end in `gate`, but `gate` does not begin a word there.
            "// delegate 3 things",
            "// aggregate 5 rows",
            // `gate` with no number is a common word in this tree's tests.
            "//! The gate for `features`: the train/play contract, stated as data.",
            "// the sign-off gate is recorded against these two values",
            // This is why `step` is not on the list.
            "// Step 2: the side to move is in the key",
            // A planning word with no number is not caught.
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
        // Only the word is exempt and not the file, so the other planning words are still refused
        // in it.
        assert!(planning_label("// item 8", "engine/src/eval.rs").is_some());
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

    /// The neighbouring tree is made up, because a real one would show what is kept private.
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
    fn a_public_document_does_not_speak_as_its_authors() {
        for (line, word) in [
            ("its speed tells us how Cadence runs", "us"),
            ("We measured it twice.", "We"),
            ("That is our plan.", "our"),
            ("The mistake was ours.", "ours"),
            ("so we're not sure", "we're"),
            ("Let's try the wider window.", "Let's"),
            ("the work was done by ourselves", "ourselves"),
            ("(us)", "us"),
            // Quoted speech is still speech. Only a word alone in its quotes is being named.
            ("\"we said so\"", "we"),
            ("tell-us more", "us"),
        ] {
            assert_eq!(first_person(line), Some(word), "{line}");
        }
    }

    #[test]
    fn a_named_word_and_words_that_hold_the_letters_pass() {
        for line in [
            "The check refuses \"we\", \"us\" and \"our\".",
            "Write `we` nowhere.",
            "`our_king` is the side to move's king",
            "The bonus is used in four of the hours.",
            "A US keyboard layout, and the US's own.",
            "The engine lets the clock run.",
            "weigh the house; focus on the tour",
        ] {
            assert_eq!(first_person(line), None, "{line}");
        }
    }

    #[test]
    fn the_authors_voice_is_refused_in_markdown_and_left_alone_in_code() {
        let prose = scan("README.md", "Its speed tells us more.\n", &|_| true);
        assert_eq!(prose.len(), 1, "{prose:?}");
        assert!(prose[0].1.contains("`us`"), "{prose:?}");
        let code = scan(NOT_ALLOWED, "// our rook is on the open file\n", &|_| true);
        assert!(code.is_empty(), "{code:?}");
    }

    /// The message hook has a copy of these words, so this test keeps the two the same.
    #[test]
    fn the_message_gate_s_words_are_this_file_s_list() {
        let gate = std::fs::read_to_string(repo_root().join(".githooks/check-message-metadata"))
            .expect("read the message gate");
        for word in FIRST_PERSON {
            assert!(gate.contains(&format!("low == \"{word}\"")), "{word}");
        }
        assert_eq!(gate.matches("low == \"").count(), FIRST_PERSON.len());
        assert_eq!(LET_US, "let's");
        assert!(gate.contains("\"let\" q \"s\""), "the contraction");
    }

    /// The message hook has a copy of this rule too, so its pattern must hold the same words and
    /// allow the same characters before the number.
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
}
