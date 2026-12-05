// SPDX-License-Identifier: GPL-3.0-or-later

//! Closing a `.tmp` a killed run left, cut to the records it holds whole.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use cadence_dataset::chunk::{Chunk, HEADER_LEN, Header, Trailer, whole_records};
use cadence_dataset::crc32::crc32;
use cadence_dataset::durable::{self, Disk, Steps};
use cadence_dataset::sha256::sha256;

use super::chunk::close;

/// A `.tmp` cut to the records it holds whole, closed as its chunk, and what was kept and dropped.
/// The cut is written to a file beside it and renamed over it only once it reads back whole, so a
/// repair that stops partway leaves the `.tmp` as it was.
///
/// # Errors
///
/// A path not ending `.tmp`, a file whose header is not a chunk's, or a file that cannot be
/// rewritten.
pub fn repair(tmp: &Path) -> Result<String, String> {
    repair_with(&mut Disk, tmp)
}

/// As `repair`, with its renames and directory syncs taken through `steps`.
///
/// # Errors
///
/// As `repair`'s, and any rename or sync `steps` fails.
pub fn repair_with(steps: &mut dyn Steps, tmp: &Path) -> Result<String, String> {
    let name = tmp.to_string_lossy();
    let Some(final_name) = name.strip_suffix(".tmp") else {
        return Err(format!("{name}: not a .tmp"));
    };
    let path = PathBuf::from(final_name);
    let bytes = fs::read(tmp).map_err(|e| format!("{name}: {e}"))?;
    if bytes.len() < HEADER_LEN {
        return Err(format!("{name}: shorter than a chunk's header"));
    }
    let head: [u8; HEADER_LEN] = bytes[..HEADER_LEN].try_into().map_err(|_| "no header")?;
    Header::decode(&head).map_err(|e| format!("{name}: {e}"))?;
    let (records, used) = whole_records(&bytes[HEADER_LEN..]);
    let dropped = bytes.len() - HEADER_LEN - used;
    let mut whole = bytes[..HEADER_LEN + used].to_vec();
    let trailer = Trailer {
        games: u32::try_from(records.len()).map_err(|e| e.to_string())?,
        plies: records.iter().map(|r| r.moves.len() as u64).sum(),
        header_crc: crc32(&head),
    };
    whole.extend_from_slice(&trailer.encode());
    Chunk::read(&whole).map_err(|e| format!("{name}: the repaired chunk does not read: {e}"))?;
    let partial = PathBuf::from(format!("{name}.partial"));
    let failed = |e: io::Error| format!("{}: {e}", partial.display());
    let mut written = File::create(&partial).map_err(failed)?;
    written.write_all(&whole).map_err(failed)?;
    written.sync_all().map_err(failed)?;
    drop(written);
    if fs::read(&partial).map_err(failed)? != whole {
        return Err(failed(io::Error::other("does not read back as written")));
    }
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let replaced = durable::publish(steps, &partial, tmp).map_err(failed)?;
    let mut notes: Vec<String> = replaced.note(tmp).into_iter().collect();
    let file = File::options()
        .write(true)
        .open(tmp)
        .map_err(|e| format!("{name}: {e}"))?;
    notes.extend(close(steps, &dir, file, tmp, &path, sha256(&whole))?);
    let mut report = format!(
        "repaired {} kept {} games dropped {dropped} bytes",
        path.display(),
        records.len()
    );
    for note in notes {
        report.push('\n');
        report.push_str(&note);
    }
    Ok(report)
}
