// SPDX-License-Identifier: GPL-3.0-or-later

//! A run's settings, read from its command line, and which builds may write a dataset at all.

use std::path::PathBuf;
use std::time::Duration;

use crate::datagen::game::Switches;
use crate::datagen::{AHEAD, number, split};
use crate::version;

#[derive(Clone, Debug)]
pub struct Settings {
    pub dir: PathBuf,
    pub run_seed: u64,
    pub threads: usize,
    pub chunk_games: u32,
    pub standard_share: u8,
    /// Recorded in every chunk's header, because they change the games.
    pub switches: Switches,
    /// Played in place of the net the build ships.
    pub net: Option<PathBuf>,
    pub host: String,
    /// As [`AHEAD`], and never below the thread count, so that every thread can hold a game.
    pub ahead: u32,
    /// How often the control files are read.
    pub poll: Duration,
    pub status_every: Duration,
}

/// Passed in and not read from the binary, so that a test built from a modified tree is not
/// refused.
#[derive(Clone, Debug)]
pub struct Build {
    pub commit_full: String,
    pub modified: bool,
    pub version: String,
    pub target: String,
    pub features: String,
    pub cfg_features: String,
    /// All zeros for the handcrafted evaluation.
    pub net_sha256: [u8; 32],
}

impl Build {
    #[must_use]
    pub fn this(net_sha256: [u8; 32]) -> Build {
        Build {
            commit_full: version::COMMIT_FULL.to_string(),
            modified: version::MODIFIED,
            version: version::VERSION.to_string(),
            target: version::TARGET.to_string(),
            features: version::TARGET_FEATURES.to_string(),
            cfg_features: version::CFG_FEATURES.to_string(),
            net_sha256,
        }
    }
}

/// The host's name comes from the `hostname` command unless `--host` gives one.
///
/// # Errors
///
/// A flag missing, unknown or malformed, or a host with no name.
pub fn settings_from_args(args: &[String]) -> Result<Settings, String> {
    let (flags, rest) = split(args)?;
    if let Some(extra) = rest.first() {
        return Err(format!("unexpected argument {extra}"));
    }
    let (mut dir, mut run_seed, mut threads, mut chunk_games, mut share, mut host) =
        (None, None, 1, 1_000, 50, None);
    let (mut switches, mut net) = (Switches::default(), None);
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
            "--net" => net = Some(PathBuf::from(value)),
            flag @ ("--stand-pat" | "--margins") => switches.set(flag, Some(value.as_str()))?,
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
        net,
        host,
        ahead,
        poll: Duration::from_secs(1),
        status_every: Duration::from_secs(60),
    })
}

/// A seed in hexadecimal, or `fresh` to draw a new one.
///
/// # Errors
///
/// Anything else.
pub fn parse_seed(value: &str) -> Result<u64, String> {
    cadence_dataset::seed::parse_seed(value)
        .ok_or_else(|| format!("bad --run-seed `{value}`: hex, or fresh"))
}

/// The standard library cannot name the host, so the `hostname` command is asked.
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

/// A chunk's header names the commit that made its games, so only a clean build of a known commit
/// may write one.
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
