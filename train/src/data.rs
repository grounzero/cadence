// SPDX-License-Identifier: GPL-3.0-or-later

//! Which files a run may train on: each must hash to the training file a manifest names, so a
//! changed byte, a holdout split or another dataset's records are refused before training starts.
//! A file its conversion stamped and unchanged in size and modification time since takes the
//! stamped hash, and `Check::Full` reads every file.

use std::fmt::Write as _;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use cadence_dataset::sha256::{Sha256, hex, sha256};
use cadence_dataset::{durable, stamp};
use cadence_nnue::{Inputs, Layout, Outputs};

use crate::export::CONVERTED;

/// The first line of a book conversion's manifest.
pub const BOOK_HEADER: &str = "# cadence book conversion, written by cadence-train book";

/// The SHA-256, in lowercase hex, of the one training file a manifest vouches for.
///
/// # Errors
///
/// A manifest neither `cadence-tools convert` nor `cadence-train book` wrote, or one naming no
/// training file or more than one.
pub fn training_sha256(manifest: &str) -> Result<String, String> {
    named(manifest, "train.bin", "records-sha256", "training file")
}

/// The SHA-256, in lowercase hex, of the one holdout split a manifest vouches for.
///
/// # Errors
///
/// As `training_sha256`, for the holdout split.
pub fn holdout_sha256(manifest: &str) -> Result<String, String> {
    named(manifest, "holdout.bin", "holdout-sha256", "holdout split")
}

/// The one hash a converter's manifest gives `file` and a book conversion's gives under `key`.
fn named(manifest: &str, file: &str, key: &str, what: &str) -> Result<String, String> {
    let first = manifest.lines().next().unwrap_or_default();
    let named: Vec<&str> = if first == CONVERTED.trim_end() {
        manifest
            .lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split('\t').collect();
                match fields.as_slice() {
                    ["file", name, sha, ..] if *name == file => Some(*sha),
                    _ => None,
                }
            })
            .collect()
    } else if first == BOOK_HEADER {
        manifest
            .lines()
            .filter_map(|line| line.strip_prefix(key)?.strip_prefix('\t'))
            .collect()
    } else {
        return Err("not a manifest cadence-tools convert or cadence-train book wrote".to_string());
    };
    match named.as_slice() {
        [one] if one.len() == 64 && one.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Ok(one.to_ascii_lowercase())
        }
        [] => Err(format!("the manifest names no {what}")),
        _ => Err(format!("the manifest names no single, well-formed {what}")),
    }
}

/// A file's SHA-256 in lowercase hex, read a mebibyte at a time.
///
/// # Errors
///
/// A file that cannot be opened or read.
pub fn file_sha256(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        let n = file
            .read(&mut buffer)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            return Ok(hex(&hasher.finish()));
        }
        hasher.update(&buffer[..n]);
    }
}

/// How a file's SHA-256 is found: from its conversion's stamp where the file is unchanged since, or
/// by reading the whole file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    Stamp,
    Full,
}

/// A file's SHA-256 by `check`, and whether the file was read for it. The stamp is looked for
/// beside each manifest, and a file no stamp vouches for is read.
fn checked_sha256(
    path: &Path,
    manifests: &[&Path],
    check: Check,
) -> Result<(String, bool), String> {
    let stamped = match check {
        Check::Stamp => manifests
            .iter()
            .find_map(|m| stamp::sha256(durable::parent(m), path)),
        Check::Full => None,
    };
    match stamped {
        Some(sha) => Ok((sha, false)),
        None => file_sha256(path).map(|sha| (sha, true)),
    }
}

/// Every data file hashes to a training file one of the manifests names, and no two to the same.
///
/// # Errors
///
/// As `matched`.
pub fn verify(data: &[&Path], manifests: &[&Path]) -> Result<(), String> {
    matched(data, manifests).map(|_| ())
}

/// `matched` by the stamp route.
///
/// # Errors
///
/// As `matched_by`.
pub fn matched<'a>(data: &[&Path], manifests: &[&'a Path]) -> Result<Vec<&'a Path>, String> {
    matched_by(data, manifests, Check::Stamp).map(|(m, _)| m)
}

/// The manifests whose training file a data file hashes to, once each and in the order given, and
/// how many data files were read to hash them.
///
/// # Errors
///
/// An unreadable file or manifest, a manifest `training_sha256` refuses, a data file whose SHA-256
/// no manifest names as its training file, or two data files with the same records.
pub fn matched_by<'a>(
    data: &[&Path],
    manifests: &[&'a Path],
    check: Check,
) -> Result<(Vec<&'a Path>, usize), String> {
    if manifests.is_empty() {
        return Err("no manifest, and a run trains only on files a manifest names".to_string());
    }
    let mut named = Vec::new();
    for manifest in manifests {
        let text = std::fs::read_to_string(manifest)
            .map_err(|e| format!("{}: {e}", manifest.display()))?;
        let sha = training_sha256(&text).map_err(|e| format!("{}: {e}", manifest.display()))?;
        named.push(sha);
    }
    let mut seen: Vec<(String, &Path)> = Vec::new();
    let mut used = vec![false; manifests.len()];
    let mut read = 0;
    for path in data {
        let (sha, was_read) = checked_sha256(path, manifests, check)?;
        read += usize::from(was_read);
        if let Some((_, earlier)) = seen.iter().find(|(s, _)| *s == sha) {
            return Err(format!(
                "{}: the same records as {} (SHA-256 {sha}), and a run reads each file once",
                path.display(),
                earlier.display()
            ));
        }
        let Some(i) = named.iter().position(|n| *n == sha) else {
            let listed: Vec<String> = named
                .iter()
                .zip(manifests)
                .map(|(n, m)| format!("{n} ({})", m.display()))
                .collect();
            return Err(format!(
                "{}: SHA-256 {sha} is not the training file any manifest names: {}",
                path.display(),
                listed.join(", ")
            ));
        };
        used[i] = true;
        seen.push((sha, path));
    }
    let matched = manifests
        .iter()
        .zip(used)
        .filter_map(|(m, u)| u.then_some(*m))
        .collect();
    Ok((matched, read))
}

/// `verify_holdout_by` by the stamp route.
///
/// # Errors
///
/// As `verify_holdout_by`.
pub fn verify_holdout(holdout: &Path, manifests: &[&Path]) -> Result<(), String> {
    verify_holdout_by(holdout, manifests, Check::Stamp).map(|_| ())
}

/// The holdout file hashes to the holdout split one of the manifests names, and whether it was read
/// to hash it.
///
/// # Errors
///
/// As `verify`, for the holdout split.
pub fn verify_holdout_by(
    holdout: &Path,
    manifests: &[&Path],
    check: Check,
) -> Result<bool, String> {
    let (sha, was_read) = checked_sha256(holdout, manifests, check)?;
    let mut named = Vec::new();
    for manifest in manifests {
        let text = std::fs::read_to_string(manifest)
            .map_err(|e| format!("{}: {e}", manifest.display()))?;
        let want = holdout_sha256(&text).map_err(|e| format!("{}: {e}", manifest.display()))?;
        if want == sha {
            return Ok(was_read);
        }
        named.push(format!("{want} ({})", manifest.display()));
    }
    Err(format!(
        "{}: SHA-256 {sha} is not the holdout split any manifest names: {}",
        holdout.display(),
        named.join(", ")
    ))
}

/// Beside a run's checkpoints, the SHA-256 of each manifest its training data matched, one a line,
/// so that an export can name only one of them.
pub const VERIFIED_MANIFESTS: &str = "verified-manifests";

/// Written beside the checkpoints, so an export names the commit that trained them, not its own.
pub const COMMIT_FILE: &str = "trainer-commit";

/// Beside a run's checkpoints, the share of the target the run took from game results, which
/// validation must read its checkpoints with.
pub const RESULT_SHARE_FILE: &str = "result-share";

/// Writes `RESULT_SHARE_FILE` in `out` for the share the run trains with.
///
/// # Errors
///
/// A file that cannot be written.
pub fn record_result_share(out: &Path, share: f32) -> Result<(), String> {
    let path = out.join(RESULT_SHARE_FILE);
    std::fs::write(&path, format!("{share}\n")).map_err(|e| format!("{}: {e}", path.display()))
}

/// The result share the run in `run` recorded, which a share given on the command line must equal.
///
/// # Errors
///
/// No share recorded in `run`, one that does not parse, or a given share that differs from it.
pub fn run_result_share(run: &Path, given: Option<f32>) -> Result<f32, String> {
    let path = run.join(RESULT_SHARE_FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "{}: {e}, so the run's result share is not known",
            path.display()
        )
    })?;
    let recorded: f32 = text
        .trim()
        .parse()
        .map_err(|_| format!("{}: {} is not a share", path.display(), text.trim()))?;
    match given {
        Some(share) if share.to_bits() != recorded.to_bits() => Err(format!(
            "--result-share {share} differs from the {recorded} the run recorded in {}",
            path.display()
        )),
        _ => Ok(recorded),
    }
}

/// The file a run leaves in its directory naming the input layout it trains with, which an export
/// writes into the net's header and a validation must build its trainer by.
pub const INPUTS_FILE: &str = "inputs";
const PLAIN: &str = "plain";
const MIRRORED: &str = "mirrored";
const BUCKETED: &str = "bucketed";

/// The layout a name on the command line or in a run's record stands for.
///
/// # Errors
///
/// A name that is no layout's.
pub fn inputs_named(name: &str) -> Result<Inputs, String> {
    match name {
        PLAIN => Ok(Inputs::Plain),
        MIRRORED => Ok(Inputs::Mirrored),
        BUCKETED => Ok(Inputs::Bucketed),
        other => Err(format!(
            "{other} is not an input layout: {PLAIN}, {MIRRORED} or {BUCKETED}"
        )),
    }
}

/// Writes `INPUTS_FILE` in `out` for the layout the run trains with.
///
/// # Errors
///
/// A file that cannot be written.
pub fn record_inputs(out: &Path, inputs: Inputs) -> Result<(), String> {
    let path = out.join(INPUTS_FILE);
    let name = match inputs {
        Inputs::Plain => PLAIN,
        Inputs::Mirrored => MIRRORED,
        Inputs::Bucketed => BUCKETED,
    };
    std::fs::write(&path, format!("{name}\n")).map_err(|e| format!("{}: {e}", path.display()))
}

/// The layout the run in `run` recorded; a run from before the record was kept is plain.
///
/// # Errors
///
/// A record that cannot be read or names no layout.
pub fn run_inputs(run: &Path) -> Result<Inputs, String> {
    let path = run.join(INPUTS_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => inputs_named(text.trim()).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Inputs::Plain),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// The file a run leaves beside `INPUTS_FILE` naming its output layers, read as `INPUTS_FILE` is.
pub const OUTPUTS_FILE: &str = "outputs";
const ONE: &str = "one";
const PIECES: &str = "pieces";

/// The output layers a name on the command line or in a run's record stands for.
///
/// # Errors
///
/// A name that is no count's.
pub fn outputs_named(name: &str) -> Result<Outputs, String> {
    match name {
        ONE => Ok(Outputs::One),
        PIECES => Ok(Outputs::ByPieces),
        other => Err(format!(
            "{other} is not an output count: {ONE}, or {PIECES} for one layer each band of pieces"
        )),
    }
}

/// Writes `OUTPUTS_FILE` in `out` for the output layers the run trains.
///
/// # Errors
///
/// A file that cannot be written.
pub fn record_outputs(out: &Path, outputs: Outputs) -> Result<(), String> {
    let path = out.join(OUTPUTS_FILE);
    let name = match outputs {
        Outputs::One => ONE,
        Outputs::ByPieces => PIECES,
    };
    std::fs::write(&path, format!("{name}\n")).map_err(|e| format!("{}: {e}", path.display()))
}

/// The output layers the run in `run` recorded; a run from before the record was kept has one.
///
/// # Errors
///
/// A record that cannot be read or names no count.
pub fn run_outputs(run: &Path) -> Result<Outputs, String> {
    let path = run.join(OUTPUTS_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => outputs_named(text.trim()).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Outputs::One),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// The input layout and the output layers the run in `run` recorded, read as each alone is.
///
/// # Errors
///
/// As `run_inputs` or `run_outputs`.
pub fn run_layout(run: &Path) -> Result<Layout, String> {
    Ok(Layout {
        inputs: run_inputs(run)?,
        outputs: run_outputs(run)?,
    })
}

/// A run's directory holds no other run's record, since a second run would overwrite the first's.
///
/// # Errors
///
/// A directory holding `COMMIT_FILE`, `VERIFIED_MANIFESTS`, `RESULT_SHARE_FILE`, `INPUTS_FILE` or
/// `OUTPUTS_FILE`.
pub fn fresh_run(out: &Path) -> Result<(), String> {
    for name in [
        COMMIT_FILE,
        VERIFIED_MANIFESTS,
        RESULT_SHARE_FILE,
        INPUTS_FILE,
        OUTPUTS_FILE,
    ] {
        if out.join(name).exists() {
            return Err(format!(
                "{} holds another run's {name}, and a run never shares its directory",
                out.display()
            ));
        }
    }
    Ok(())
}

/// Writes `VERIFIED_MANIFESTS` in `out` for the manifests the run verified.
///
/// # Errors
///
/// An unreadable manifest, or a file that cannot be written.
pub fn record_manifests(out: &Path, manifests: &[&Path]) -> Result<(), String> {
    let mut text = String::new();
    for manifest in manifests {
        let _ = writeln!(text, "{}\t{}", file_sha256(manifest)?, manifest.display());
    }
    let path = out.join(VERIFIED_MANIFESTS);
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// The manifest an export names is one the run in `run` verified.
///
/// # Errors
///
/// No `VERIFIED_MANIFESTS` in `run`, or a manifest it does not list.
pub fn verify_export(run: &Path, manifest: &[u8]) -> Result<(), String> {
    let path = run.join(VERIFIED_MANIFESTS);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let sha = hex(&sha256(manifest));
    if text
        .lines()
        .any(|line| line.split('\t').next() == Some(sha.as_str()))
    {
        return Ok(());
    }
    Err(format!(
        "the manifest, SHA-256 {sha}, is not one the run verified, as {} lists them",
        path.display()
    ))
}
