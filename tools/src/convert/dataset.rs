// SPDX-License-Identifier: GPL-3.0-or-later

//! The inputs: a dataset's manifest, and its provenance and listing held to each chunk it names.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use cadence_dataset::chunk::Header;
use cadence_dataset::sha256::{hex, sha256};

/// One dataset's manifest: its provenance, and each chunk with its SHA-256.
pub(super) struct Dataset {
    pub(super) manifest: PathBuf,
    pub(super) dir: PathBuf,
    pub(super) sha256: String,
    pub(super) provenance: BTreeMap<String, String>,
    pub(super) chunks: Vec<(String, String)>,
}

pub(super) fn read_manifest(path: &Path) -> Result<Dataset, String> {
    let text = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let digest = hex(&sha256(&text));
    let text = String::from_utf8(text).map_err(|_| format!("{}: not text", path.display()))?;
    let (mut chunks, mut provenance) = (Vec::new(), BTreeMap::new());
    let mut rows = false;
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        if line.starts_with("chunk\t") {
            rows = true;
        } else if !rows {
            if let Some((field, value)) = line.split_once('\t') {
                provenance.insert(field.to_string(), value.to_string());
            }
        } else {
            let mut fields = line.split('\t');
            let (Some(name), Some(sha)) = (fields.next(), fields.next()) else {
                return Err(format!(
                    "{}: a chunk row `{line}` does not parse",
                    path.display()
                ));
            };
            chunks.push((name.to_string(), sha.to_string()));
        }
    }
    if chunks.is_empty() {
        return Err(format!("{}: lists no chunk", path.display()));
    }
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
        _ => PathBuf::from("."),
    };
    Ok(Dataset {
        manifest: path.to_path_buf(),
        dir,
        sha256: digest,
        provenance,
        chunks,
    })
}

/// A chunk's header against its manifest's provenance, so a manifest edited with every hash left
/// matching is still refused.
pub(super) fn check_provenance(set: &Dataset, name: &str, h: &Header) -> Result<(), String> {
    let fields = [
        ("commit", hex(&h.commit)),
        ("version", h.version.clone()),
        ("nodes", h.nodes.to_string()),
        ("screen-nodes", h.screen_nodes.to_string()),
        ("hash", h.hash_mb.to_string()),
        ("random-plies", h.random_plies.to_string()),
        ("window", h.window.to_string()),
        ("standard-share", h.standard_share.to_string()),
        ("chunk-games", h.games_planned.to_string()),
        ("run-seeds", format!("{:016x}", h.run_seed)),
    ];
    for (field, have) in fields {
        let want = set
            .provenance
            .get(field)
            .ok_or_else(|| format!("{}: names no {field}", set.manifest.display()))?;
        let agrees = if field == "run-seeds" {
            want.split_whitespace().any(|seed| seed == have)
        } else {
            *want == have
        };
        if !agrees {
            return Err(format!(
                "{name}: {field} {have} in its header, and the manifest says {want}"
            ));
        }
    }
    // A manifest names the stand pat only where it failed soft.
    let have = if h.stand_pat_fail_soft == 0 {
        "fail-hard"
    } else {
        "fail-soft"
    };
    let want = set
        .provenance
        .get("stand-pat")
        .map_or("fail-hard", String::as_str);
    if have != want {
        return Err(format!(
            "{name}: stand-pat {have} in its header, and the manifest says {want}"
        ));
    }
    // And the margins only where they read the table.
    let have = if h.table_margins == 0 {
        "static"
    } else {
        "table"
    };
    let want = set
        .provenance
        .get("margins")
        .map_or("static", String::as_str);
    if have != want {
        return Err(format!(
            "{name}: margins {have} in its header, and the manifest says {want}"
        ));
    }
    Ok(())
}

/// Before any record is read: every chunk in the directory listed, every listed chunk present, and
/// each one's SHA-256 the manifest's and its sidecar's.
pub(super) fn check_listing(set: &Dataset) -> Result<(), String> {
    let listed: BTreeMap<&str, &str> = set
        .chunks
        .iter()
        .map(|(n, s)| (n.as_str(), s.as_str()))
        .collect();
    for entry in fs::read_dir(&set.dir).map_err(|e| format!("{}: {e}", set.dir.display()))? {
        let name = entry.map_err(|e| e.to_string())?.file_name();
        let name = name.to_string_lossy();
        if Path::new(&*name).extension().is_some_and(|e| e == "cdg") && !listed.contains_key(&*name)
        {
            return Err(format!(
                "{name} is in {} and not in its manifest",
                set.dir.display()
            ));
        }
    }
    for (name, sha) in &set.chunks {
        let path = set.dir.join(name);
        let bytes = fs::read(&path).map_err(|_| format!("{name} is listed and missing"))?;
        let digest = hex(&sha256(&bytes));
        if &digest != sha {
            return Err(format!(
                "{name}: SHA-256 {digest}, and the manifest says {sha}"
            ));
        }
        let side = set.dir.join(format!("{name}.sha256"));
        let text = fs::read_to_string(&side).map_err(|_| format!("{name}.sha256 is missing"))?;
        let said = text.split_whitespace().next().unwrap_or("");
        if said != digest {
            return Err(format!(
                "{name}: SHA-256 {digest}, and its sidecar says {said}"
            ));
        }
    }
    Ok(())
}
