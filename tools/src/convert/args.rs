// SPDX-License-Identifier: GPL-3.0-or-later

//! The command line into a `Request`: the usage, the adjudication rule, the piece-keep file and
//! the seed.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use cadence_dataset::constants::MATE_BOUND;
use cadence_dataset::sha256::{hex, sha256};

use super::counts::PIECE_ROWS;
use super::{Adjudication, Request};

pub(super) const USAGE: &str = "usage: cadence-tools convert --manifest FILE [--manifest FILE]... --out DIR \
     --shuffle-seed HEX|fresh [--every 10] [--standard-share P] [--score-cap N] [--swing-cap N] \
     [--dedup] [--max-copies N] [--report-sample N] [--adjudicate WIN,PLIES,DRAW,PLIES \
     [--adjudicate-share P]] [--piece-keep FILE] [--contradiction-skip K] [--mate-score N]";

pub(super) fn request_from(args: &[String]) -> Result<Request, String> {
    let mut request = Request {
        manifests: Vec::new(),
        out: PathBuf::new(),
        every: 10,
        shuffle_seed: 0,
        standard_share: None,
        score_cap: None,
        swing_cap: None,
        dedup: false,
        max_copies: None,
        report_sample: 1,
        adjudicate: None,
        adjudicate_share: 100,
        piece_keep: None,
        contradiction_skip: None,
        mate_score: None,
    };
    let (mut out, mut seed, mut share) = (None, None, None);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if arg == "--dedup" {
            request.dedup = true;
            continue;
        }
        let value = it.next().ok_or_else(|| format!("{arg} takes a value"))?;
        let bad = || format!("bad {arg} `{value}`");
        match arg.as_str() {
            "--manifest" => request.manifests.push(PathBuf::from(value)),
            "--out" => out = Some(PathBuf::from(value)),
            "--every" => {
                request.every = value.parse().map_err(|_| bad())?;
                if request.every < 2 {
                    return Err(format!(
                        "--every {value} is refused: 0 holds out nothing and 1 trains on nothing"
                    ));
                }
            }
            "--shuffle-seed" => seed = Some(parse_seed(value).ok_or_else(bad)?),
            "--standard-share" => {
                let share: u8 = value.parse().map_err(|_| bad())?;
                if share > 100 {
                    return Err(bad());
                }
                request.standard_share = Some(share);
            }
            "--score-cap" => request.score_cap = Some(value.parse().map_err(|_| bad())?),
            "--swing-cap" => request.swing_cap = Some(value.parse().map_err(|_| bad())?),
            "--max-copies" => match value.parse::<u8>() {
                Ok(0) => return Err("--max-copies 0 is refused: it trains on nothing".to_string()),
                Ok(cap) => request.max_copies = Some(cap),
                Err(_) => return Err(format!("bad {arg} `{value}`: 1 to 255")),
            },
            "--report-sample" => match value.parse::<u32>() {
                Ok(n) if n >= 1 => request.report_sample = n,
                _ => return Err(format!("bad {arg} `{value}`: 1 reads every key")),
            },
            "--adjudicate" => request.adjudicate = Some(parse_rule(value).ok_or_else(bad)?),
            "--adjudicate-share" => match value.parse::<u8>() {
                Ok(p) if (1..=100).contains(&p) => share = Some(p),
                _ => return Err(format!("bad {arg} `{value}`: a percent of games, 1 to 100")),
            },
            "--piece-keep" => request.piece_keep = Some(read_piece_keep(Path::new(value))?),
            "--contradiction-skip" => match value.parse::<u16>() {
                Ok(k) if k >= 1 => request.contradiction_skip = Some(k),
                _ => {
                    return Err(format!(
                        "bad {arg} `{value}`: a slope in centipawns, 1 or more"
                    ));
                }
            },
            "--mate-score" => match value.parse::<i16>() {
                Ok(n) if (1..MATE_BOUND).contains(&n) => request.mate_score = Some(n),
                _ => return Err(format!("bad {arg} `{value}`: 1 to {}", MATE_BOUND - 1)),
            },
            other => return Err(format!("unknown flag {other}")),
        }
    }
    match (share, request.adjudicate) {
        (Some(_), None) => return Err("--adjudicate-share needs --adjudicate".to_string()),
        (Some(p), Some(_)) => request.adjudicate_share = p,
        (None, _) => {}
    }
    if request.manifests.is_empty() {
        return Err("--manifest is required".to_string());
    }
    request.out = out.ok_or("--out is required")?;
    request.shuffle_seed =
        seed.ok_or("--shuffle-seed is required: a hex seed, or fresh to draw one")?;
    Ok(request)
}

/// `WIN,PLIES,DRAW,PLIES`: the two bounds in centipawns, each with its run of plies.
fn parse_rule(value: &str) -> Option<Adjudication> {
    let fields: Vec<&str> = value.split(',').collect();
    let [win, win_plies, draw, draw_plies] = fields.as_slice() else {
        return None;
    };
    let rule = Adjudication {
        win_cp: win.parse().ok()?,
        win_plies: win_plies.parse().ok()?,
        draw_cp: draw.parse().ok()?,
        draw_plies: draw_plies.parse().ok()?,
    };
    (rule.win_cp > 0 && rule.draw_cp >= 0 && rule.win_plies + rule.draw_plies > 0).then_some(rule)
}

/// A table of `PIECES PERCENT` lines, a piece count it leaves out kept whole, with the file's
/// SHA-256 for the manifest.
fn read_piece_keep(path: &Path) -> Result<([u8; PIECE_ROWS], String), String> {
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let text = std::str::from_utf8(&bytes).map_err(|_| format!("{}: not text", path.display()))?;
    let mut table = [100_u8; PIECE_ROWS];
    for line in text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
    {
        let mut fields = line.split_whitespace();
        let row = (fields.next(), fields.next(), fields.next());
        let (Some(pieces), Some(percent), None) = row else {
            return Err(format!(
                "{}: `{line}` is not PIECES PERCENT",
                path.display()
            ));
        };
        match (pieces.parse::<usize>(), percent.parse::<u8>()) {
            (Ok(p), Ok(keep)) if (2..PIECE_ROWS).contains(&p) && keep <= 100 => table[p] = keep,
            _ => {
                return Err(format!(
                    "{}: `{line}` is not a piece count from 2 to {} and a percent to 100",
                    path.display(),
                    PIECE_ROWS - 1
                ));
            }
        }
    }
    Ok((table, hex(&sha256(&bytes))))
}

/// Hex, or `fresh` for one drawn from the per-process hasher keys, the time and the process.
fn parse_seed(value: &str) -> Option<u64> {
    if value == "fresh" {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let keys = std::hash::RandomState::new();
        return Some(std::hash::BuildHasher::hash_one(
            &keys,
            (nanos, std::process::id()),
        ));
    }
    u64::from_str_radix(value, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::request_from;

    /// The cap is one to 255 copies, and absent unless asked.
    #[test]
    fn the_copies_cap_takes_one_to_255() {
        let ask = |cap: &str| {
            let args: Vec<String> = [
                "--manifest",
                "m",
                "--out",
                "o",
                "--shuffle-seed",
                "1",
                "--max-copies",
                cap,
            ]
            .iter()
            .map(ToString::to_string)
            .collect();
            request_from(&args).map(|r| r.max_copies)
        };
        assert_eq!(ask("32"), Ok(Some(32)));
        assert_eq!(ask("255"), Ok(Some(255)));
        assert!(ask("0").is_err_and(|e| e.contains("trains on nothing")));
        assert!(ask("256").is_err_and(|e| e.contains("1 to 255")));
        let none: Vec<String> = ["--manifest", "m", "--out", "o", "--shuffle-seed", "1"]
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(request_from(&none).map(|r| r.max_copies), Ok(None));
    }
}
