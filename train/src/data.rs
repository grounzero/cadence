// SPDX-License-Identifier: GPL-3.0-or-later

//! Decides which files a run may train on, each of which must hash to the training file that a
//! manifest names. A file that still has the size and time its conversion stamped takes the stamped
//! hash, and only `Check::Full` reads every file.

use std::fmt::Write as _;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use cadence_dataset::sha256::{Sha256, hex, sha256};
use cadence_dataset::{durable, stamp};
use cadence_nnue::{Inputs, Layout, Outputs};

use crate::export::CONVERTED;

/// The first line of the manifest that `cadence-train book` writes, which tells it from a
/// converter's manifest.
pub const BOOK_HEADER: &str = "# cadence book conversion, written by cadence-train book";

/// Returns the hash in lowercase hex.
///
/// # Errors
///
/// Fails if neither `cadence-tools convert` nor `cadence-train book` wrote the manifest, or if it
/// does not name exactly one training file.
pub fn training_sha256(manifest: &str) -> Result<String, String> {
    named(manifest, "train.bin", "records-sha256", "training file")
}

/// Returns the hash in lowercase hex.
///
/// # Errors
///
/// Fails as `training_sha256` does, for the holdout split.
pub fn holdout_sha256(manifest: &str) -> Result<String, String> {
    named(manifest, "holdout.bin", "holdout-sha256", "holdout split")
}

/// A converter's manifest gives the hash beside the name `file`, and a book conversion's gives it
/// under `key`.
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

/// # Errors
///
/// Fails if the file cannot be opened or read.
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

/// `Stamp` takes the hash from the stamp the conversion left, if the file's size and modification
/// time are unchanged since. `Full` always reads the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    Stamp,
    Full,
}

/// Also returns whether the file was read. A file that no stamp vouches for is read even under
/// `Check::Stamp`.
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

/// # Errors
///
/// Fails as `matched` does.
pub fn verify(data: &[&Path], manifests: &[&Path]) -> Result<(), String> {
    matched(data, manifests).map(|_| ())
}

/// Takes hashes from the conversions' stamps, as `Check::Stamp` does.
///
/// # Errors
///
/// Fails as `matched_by` does.
pub fn matched<'a>(data: &[&Path], manifests: &[&'a Path]) -> Result<Vec<&'a Path>, String> {
    matched_by(data, manifests, Check::Stamp).map(|(m, _)| m)
}

/// Returns the manifests that a data file matched, once each and in the order given, and how many
/// data files had to be read.
///
/// # Errors
///
/// Fails if there is no manifest, a file cannot be read, `training_sha256` refuses a manifest, a
/// data file is not the training file of any manifest, or two data files hold the same records.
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

/// Takes the hash from the conversion's stamp, as `Check::Stamp` does.
///
/// # Errors
///
/// Fails as `verify_holdout_by` does.
pub fn verify_holdout(holdout: &Path, manifests: &[&Path]) -> Result<(), String> {
    verify_holdout_by(holdout, manifests, Check::Stamp).map(|_| ())
}

/// Returns whether the file had to be read.
///
/// # Errors
///
/// Fails if a file cannot be read, `holdout_sha256` refuses a manifest, or `holdout` is not the
/// holdout split of any manifest.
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

/// A file beside a run's checkpoints with the SHA-256 of each manifest its training data matched.
/// An export may name only one of these.
pub const VERIFIED_MANIFESTS: &str = "verified-manifests";

/// A file beside a run's checkpoints with the commit that trained them, so that an export names
/// that commit and not its own.
pub const COMMIT_FILE: &str = "trainer-commit";

/// A file beside a run's checkpoints with the share of the target that came from game results,
/// which is the last one if the share moved. Validation scores the checkpoints with it unless
/// `--score-share` gives another.
pub const RESULT_SHARE_FILE: &str = "result-share";

/// # Errors
///
/// Fails if the file cannot be written.
pub fn record_result_share(out: &Path, share: f32) -> Result<(), String> {
    let path = out.join(RESULT_SHARE_FILE);
    std::fs::write(&path, format!("{share}\n")).map_err(|e| format!("{}: {e}", path.display()))
}

/// A share given on the command line must equal the one the run recorded.
///
/// # Errors
///
/// Fails if the run recorded no share, the record does not parse or `given` differs from it.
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

/// A file in a run's directory with the input layout the run trains. An export writes the layout
/// into the net's header, and a validation must build its trainer by it.
pub const INPUTS_FILE: &str = "inputs";
const PLAIN: &str = "plain";
const MIRRORED: &str = "mirrored";
const BUCKETED: &str = "bucketed";

/// # Errors
///
/// Fails on a name that no layout has.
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

/// # Errors
///
/// Fails if the file cannot be written.
pub fn record_inputs(out: &Path, inputs: Inputs) -> Result<(), String> {
    let path = out.join(INPUTS_FILE);
    let name = match inputs {
        Inputs::Plain => PLAIN,
        Inputs::Mirrored => MIRRORED,
        Inputs::Bucketed => BUCKETED,
    };
    std::fs::write(&path, format!("{name}\n")).map_err(|e| format!("{}: {e}", path.display()))
}

/// A missing record means plain, the only layout that a run without one could have trained.
///
/// # Errors
///
/// Fails if the record cannot be read or names no layout.
pub fn run_inputs(run: &Path) -> Result<Inputs, String> {
    let path = run.join(INPUTS_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => inputs_named(text.trim()).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Inputs::Plain),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// A file beside `INPUTS_FILE` with the output layers the run trains, read in the same way.
pub const OUTPUTS_FILE: &str = "outputs";
const ONE: &str = "one";
const PIECES: &str = "pieces";

/// # Errors
///
/// Fails on a name that no count has.
pub fn outputs_named(name: &str) -> Result<Outputs, String> {
    match name {
        ONE => Ok(Outputs::One),
        PIECES => Ok(Outputs::ByPieces),
        other => Err(format!(
            "{other} is not an output count: {ONE}, or {PIECES} for one layer each band of pieces"
        )),
    }
}

/// # Errors
///
/// Fails if the file cannot be written.
pub fn record_outputs(out: &Path, outputs: Outputs) -> Result<(), String> {
    let path = out.join(OUTPUTS_FILE);
    let name = match outputs {
        Outputs::One => ONE,
        Outputs::ByPieces => PIECES,
    };
    std::fs::write(&path, format!("{name}\n")).map_err(|e| format!("{}: {e}", path.display()))
}

/// A missing record means one layer, the only count that a run without one could have trained.
///
/// # Errors
///
/// Fails if the record cannot be read or names no count.
pub fn run_outputs(run: &Path) -> Result<Outputs, String> {
    let path = run.join(OUTPUTS_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => outputs_named(text.trim()).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Outputs::One),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// # Errors
///
/// Fails as `run_inputs` or `run_outputs` does.
pub fn run_layout(run: &Path) -> Result<Layout, String> {
    Ok(Layout {
        inputs: run_inputs(run)?,
        outputs: run_outputs(run)?,
    })
}

/// Each run needs a directory of its own, because a second run would overwrite the first one's
/// records.
///
/// # Errors
///
/// Fails if the directory already holds one of the records a run writes.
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

/// # Errors
///
/// Fails if a manifest cannot be read or the file cannot be written.
pub fn record_manifests(out: &Path, manifests: &[&Path]) -> Result<(), String> {
    let mut text = String::new();
    for manifest in manifests {
        let _ = writeln!(text, "{}\t{}", file_sha256(manifest)?, manifest.display());
    }
    let path = out.join(VERIFIED_MANIFESTS);
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// # Errors
///
/// Fails if the run in `run` recorded no manifests, or `manifest` is not one of them.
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
