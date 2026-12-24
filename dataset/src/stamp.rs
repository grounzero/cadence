// SPDX-License-Identifier: GPL-3.0-or-later

//! A list of the position files a conversion wrote, each with its SHA-256, its size and its
//! modification time. While the size and the time are unchanged, a reader can take the hash from
//! here and need not read the file again.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

pub const FILE: &str = "verified.tsv";

pub const HEADER: &str = "# cadence verified files, written by cadence-tools convert";

fn seen(path: &Path) -> Option<(u64, u128)> {
    let meta = fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((meta.len(), modified.as_nanos()))
}

/// `files` gives each file's name in `dir` and its SHA-256 in lower-case hexadecimal, as worked out
/// while it was written.
///
/// # Errors
///
/// A file whose size or modification time cannot be read.
pub fn text(dir: &Path, files: &[(&str, &str)]) -> Result<String, String> {
    let mut text = format!("{HEADER}\nfile\tsha256\tbytes\tmodified-ns\n");
    for (name, sha) in files {
        let path = dir.join(name);
        let (bytes, nanos) = seen(&path)
            .ok_or_else(|| format!("{}: no size or modification time", path.display()))?;
        let _ = writeln!(text, "{name}\t{sha}\t{bytes}\t{nanos}");
    }
    Ok(text)
}

/// Gives `None` if the list in `dir` does not name `path`, or if the file has changed since. The
/// caller must then hash the file itself.
#[must_use]
pub fn sha256(dir: &Path, path: &Path) -> Option<String> {
    let text = fs::read_to_string(dir.join(FILE)).ok()?;
    let mut lines = text.lines();
    if lines.next() != Some(HEADER) {
        return None;
    }
    let path = fs::canonicalize(path).ok()?;
    let (bytes, nanos) = seen(&path)?;
    lines.skip(1).find_map(|line| {
        let fields: Vec<&str> = line.split('\t').collect();
        let [name, sha, b, n] = fields.as_slice() else {
            return None;
        };
        let same = fs::canonicalize(dir.join(name)).ok()? == path
            && b.parse() == Ok(bytes)
            && n.parse() == Ok(nanos)
            && sha.len() == 64
            && sha.bytes().all(|c| c.is_ascii_hexdigit());
        same.then(|| sha.to_ascii_lowercase())
    })
}
