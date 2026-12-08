// SPDX-License-Identifier: GPL-3.0-or-later

//! What a run writes and how, read from its command line, and the builds that may write one.

use std::path::PathBuf;
use std::time::Duration;

use super::shipped_net_sha256;
use crate::datagen::game::Switches;
use crate::datagen::{AHEAD, number, split};
use crate::version;

/// What a run writes and how.
#[derive(Clone, Debug)]
pub struct Settings {
    pub dir: PathBuf,
    pub run_seed: u64,
    pub threads: usize,
    pub chunk_games: u32,
    pub standard_share: u8,
    /// `--stand-pat fail-soft` and `--margins table`, each recorded in every chunk's header.
    pub switches: Switches,
    pub host: String,
    /// Games handed out past the next to be written, at least the thread count.
    pub ahead: u32,
    /// How often the control files are read and how often `STATUS` is rewritten.
    pub poll: Duration,
    pub status_every: Duration,
}

/// What the binary was built from, passed in so a test's modified tree is not refused.
#[derive(Clone, Debug)]
pub struct Build {
    pub commit_full: String,
    pub modified: bool,
    pub version: String,
    pub target: String,
    pub features: String,
    pub cfg_features: String,
    /// The played net's SHA-256, zero for the handcrafted evaluation.
    pub net_sha256: [u8; 32],
}

impl Build {
    #[must_use]
    pub fn this() -> Build {
        Build {
            commit_full: version::COMMIT_FULL.to_string(),
            modified: version::MODIFIED,
            version: version::VERSION.to_string(),
            target: version::TARGET.to_string(),
            features: version::TARGET_FEATURES.to_string(),
            cfg_features: version::CFG_FEATURES.to_string(),
            net_sha256: shipped_net_sha256(),
        }
    }
}

/// A run's settings from its command line, the host from `hostname` unless `--host` names it.
///
/// # Errors
///
/// A flag missing, unknown or malformed.
pub fn settings_from_args(args: &[String]) -> Result<Settings, String> {
    let (flags, rest) = split(args)?;
    if let Some(extra) = rest.first() {
        return Err(format!("unexpected argument {extra}"));
    }
    let (mut dir, mut run_seed, mut threads, mut chunk_games, mut share, mut host) =
        (None, None, 1, 1_000, 50, None);
    let mut switches = Switches::default();
    for (name, value) in &flags {
        match name.as_str() {
            "--out" => dir = Some(PathBuf::from(value)),
            "--run-seed" => run_seed = Some(parse_seed(value)?),
            "--threads" => {
                threads = usize::try_from(number(name, value)?).map_err(|_| "bad --threads")?;
            }
            "--chunk-games" => {
                chunk_games =
                    u32::try_from(number(name, value)?).map_err(|_| "bad --chunk-games")?;
            }
            "--standard-share" => {
                share = u8::try_from(number(name, value)?).map_err(|_| "bad --standard-share")?;
            }
            "--host" => host = Some(value.clone()),
            "--stand-pat" => {
                switches.stand_pat_fail_soft = match value.as_str() {
                    "fail-hard" => false,
                    "fail-soft" => true,
                    _ => return Err(format!("bad --stand-pat `{value}`: fail-hard or fail-soft")),
                };
            }
            "--margins" => {
                switches.table_margins = match value.as_str() {
                    "static" => false,
                    "table" => true,
                    _ => return Err(format!("bad --margins `{value}`: static or table")),
                };
            }
            other => return Err(format!("unknown flag {other}")),
        }
    }
    let dir = dir.ok_or("--out is required")?;
    let run_seed = run_seed.ok_or("--run-seed is required: a hex seed, or fresh to draw one")?;
    let host = match host {
        Some(host) => host,
        None => hostname()?,
    };
    let ahead = u32::try_from(AHEAD.max(threads as u64)).unwrap_or(u32::MAX);
    Ok(Settings {
        dir,
        run_seed,
        threads,
        chunk_games,
        standard_share: share,
        switches,
        host,
        ahead,
        poll: Duration::from_secs(1),
        status_every: Duration::from_secs(60),
    })
}

/// Hex, or `fresh` for one drawn from the per-process hasher keys, the time and the process.
///
/// # Errors
///
/// Neither.
pub fn parse_seed(value: &str) -> Result<u64, String> {
    cadence_dataset::seed::parse_seed(value)
        .ok_or_else(|| format!("bad --run-seed `{value}`: hex, or fresh"))
}

/// The standard library has no call for it, so the command is asked.
fn hostname() -> Result<String, String> {
    let out = std::process::Command::new("hostname")
        .output()
        .map_err(|e| format!("hostname: {e}; name the host with --host"))?;
    let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || name.is_empty() {
        return Err("hostname named no host; name it with --host".to_string());
    }
    Ok(name)
}

/// Why this build may not write a dataset, or `None`.
#[must_use]
pub fn build_refusal(commit_full: &str, modified: bool) -> Option<&'static str> {
    if commit_full.len() != 40 || !commit_full.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(
            "this binary was built with no commit known; datagen run writes only from a git checkout",
        );
    }
    if modified {
        return Some(
            "this binary was built from a modified tree; datagen run writes only from a clean checkout",
        );
    }
    None
}
