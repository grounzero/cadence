// SPDX-License-Identifier: GPL-3.0-or-later

//! Loads each checkpoint soon after the trainer saves it, so that a run stops at the first one the
//! engine could not load.

use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use cadence_nnue::net::HEADER_LEN;
use cadence_nnue::{HIDDEN, Layout, Provenance};

use crate::export::{PADDING, export, width_within};

/// Stands in for the trainer's commit, which a checkpoint does not name yet.
const UNNAMED: &str = "0000000000000000000000000000000000000000";

/// A file beside the checkpoints with each one's name and its [`output_sum`], in the order they
/// were saved.
pub const OUTPUT_SUMS: &str = "output-sums";

/// Returns the summed size of the largest output layer's quantised weights, both perspectives
/// together; `payload` may carry the trainer's padding. The engine's loader does not limit this
/// figure: it limits each perspective on its own, in blocks of `OUTPUT_BLOCK` lanes.
#[must_use]
pub fn output_sum(payload: &[u8], layout: impl Into<Layout>) -> u64 {
    let layout = layout.into();
    let hidden = width_within(payload.len(), layout).unwrap_or(HIDDEN);
    let magnitudes: Vec<u64> = payload
        .as_chunks::<2>()
        .0
        .iter()
        .skip(layout.inputs.rows() * hidden + hidden)
        .take(layout.outputs.count() * 2 * hidden)
        .map(|&w| u64::from(i16::from_le_bytes(w).unsigned_abs()))
        .collect();
    magnitudes
        .chunks(2 * hidden)
        .map(|layer| layer.iter().sum())
        .max()
        .unwrap_or(0)
}

/// Loads each checkpoint of run `id` saved since the last call. A file still being written has the
/// wrong length and is left for the next call.
///
/// # Errors
///
/// Fails at the first checkpoint the engine's loader refuses, or if a file cannot be read or
/// written.
pub fn check_saved(
    out: &Path,
    id: &str,
    hidden: usize,
    layout: impl Into<Layout>,
    seen: &mut BTreeSet<PathBuf>,
) -> Result<(), String> {
    let layout = layout.into();
    let whole = layout.payload_len(hidden).next_multiple_of(PADDING);
    let mut saved = Vec::new();
    for entry in std::fs::read_dir(out).map_err(|e| format!("{}: {e}", out.display()))? {
        let dir = entry.map_err(|e| format!("{}: {e}", out.display()))?.path();
        let superbatch = dir.file_name().and_then(|n| {
            n.to_str()?
                .strip_prefix(id)?
                .strip_prefix('-')?
                .parse()
                .ok()
        });
        if let Some(superbatch) = superbatch.filter(|_: &usize| !seen.contains(&dir)) {
            saved.push((superbatch, dir));
        }
    }
    saved.sort();
    for (_, dir) in saved {
        let file = dir.join("quantised.bin");
        if std::fs::metadata(&file).map_or(true, |m| m.len() != whole as u64) {
            continue;
        }
        let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let unnamed = Provenance::External("checkpoint".to_string());
        let net = export(&bytes, layout, unnamed, UNNAMED, b"")
            .map_err(|e| format!("{}: {e}, so the run is stopped", dir.display()))?;
        let name = dir
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let sum = output_sum(&net.to_bytes()[HEADER_LEN..], layout);
        let line = format!("{name}\t{sum}\n");
        let sums = out.join(OUTPUT_SUMS);
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&sums)
            .and_then(|mut f| f.write_all(line.as_bytes()))
            .map_err(|e| format!("{}: {e}", sums.display()))?;
        seen.insert(dir);
    }
    Ok(())
}

/// Runs after training. Every checkpoint the run was to save must have been loaded, so that one the
/// scans never saw is refused and not passed over.
///
/// # Errors
///
/// Fails as `check_saved` does, or if an expected checkpoint was never loaded.
pub fn check_all(
    out: &Path,
    id: &str,
    hidden: usize,
    layout: impl Into<Layout>,
    expected: &[PathBuf],
    seen: &mut BTreeSet<PathBuf>,
) -> Result<usize, String> {
    check_saved(out, id, hidden, layout, seen)?;
    if let Some(missing) = expected.iter().find(|c| !seen.contains(*c)) {
        return Err(format!(
            "{}: never loaded, its quantised.bin missing or not a whole checkpoint's length",
            missing.display()
        ));
    }
    Ok(expected.len())
}
