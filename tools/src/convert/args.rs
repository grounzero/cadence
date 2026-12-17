// SPDX-License-Identifier: GPL-3.0-or-later

//! The command line into a `Request`: the usage, the adjudication rule, the piece-keep file and
//! the seed.

use std::fs;
use std::path::{Path, PathBuf};

use cadence_dataset::constants::MATE_BOUND;
use cadence_dataset::seed::parse_seed;
use cadence_dataset::sha256::{hex, sha256};

use super::counts::PIECE_ROWS;
use super::{Adjudication, Request};

pub(super) const USAGE: &str = "usage: cadence-tools convert --manifest FILE [--manifest FILE]... --out DIR \
     --shuffle-seed HEX|fresh [--every 10] [--standard-share P] [--score-cap N] [--swing-cap N] \
     [--dedup] [--max-copies N] [--report-sample N] [--adjudicate WIN,PLIES,DRAW,PLIES \
     [--adjudicate-share P]] [--piece-keep FILE] [--contradiction-skip K] [--mate-score N] \
     [--values DIR [--values-scale PERMILLE] [--disagreement-keep FLOOR,FULL] \
     [--disagreement-copy N]] [--proven DIR --proven-score N] [--threads N] [--copy-shards N]";

const NEEDS_VALUES: &str =
    "--values-scale, --disagreement-keep and --disagreement-copy need --values";

/// A request that asks for nothing yet: no input, no output, and every filter off.
fn blank() -> Request {
    Request {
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
        values: None,
        values_scale: 1_000,
        disagreement_keep: None,
        disagreement_copy: None,
        proven: None,
        proven_score: None,
        threads: std::thread::available_parallelism().map_or(1, std::num::NonZero::get),
        copy_shards: 1,
    }
}

/// A count of 1 to `most`.
fn count(arg: &str, value: &str, most: usize) -> Result<usize, String> {
    match value.parse::<usize>() {
        Ok(n) if (1..=most).contains(&n) => Ok(n),
        _ if most == usize::MAX => Err(format!("bad {arg} `{value}`: 1 or more")),
        _ => Err(format!("bad {arg} `{value}`: 1 to {most}")),
    }
}

/// Shards decide the cap only, and deduplication reads every key at once whatever the shards.
fn sharded(request: &Request) -> Result<(), String> {
    if request.copy_shards > 1 && (request.max_copies.is_none() || request.dedup) {
        return Err(
            "--copy-shards needs --max-copies and refuses --dedup, which reads every key at once"
                .to_string(),
        );
    }
    Ok(())
}

/// The tables' proven results are read only with the score a proven win is held at.
fn proven_paired(request: &Request) -> Result<(), String> {
    if request.proven.is_some() != request.proven_score.is_some() {
        return Err("--proven and --proven-score go together".to_string());
    }
    Ok(())
}

pub(super) fn request_from(args: &[String]) -> Result<Request, String> {
    let mut request = blank();
    let (mut out, mut seed, mut share) = (None, None, None);
    let (mut scale, mut keep, mut copy) = (None, None, None);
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
            "--values" => request.values = Some(PathBuf::from(value)),
            "--values-scale" => match value.parse::<u16>() {
                Ok(n) if n >= 1 => scale = Some(n),
                _ => return Err(format!("bad {arg} `{value}`: per mille, 1 or more")),
            },
            "--disagreement-keep" => keep = Some(parse_keep(value).ok_or_else(bad)?),
            "--disagreement-copy" => match value.parse::<u16>() {
                Ok(n) if (1..=1_000).contains(&n) => copy = Some(n),
                _ => return Err(format!("bad {arg} `{value}`: thousandths, 1 to 1000")),
            },
            "--proven" => request.proven = Some(PathBuf::from(value)),
            "--proven-score" => match value.parse::<i16>() {
                Ok(n) if (1..MATE_BOUND).contains(&n) => request.proven_score = Some(n),
                _ => return Err(format!("bad {arg} `{value}`: 1 to {}", MATE_BOUND - 1)),
            },
            "--threads" => request.threads = count(arg, value, usize::MAX)?,
            "--copy-shards" => request.copy_shards = count(arg, value, 4_096)?,
            other => return Err(format!("unknown flag {other}")),
        }
    }
    match (share, request.adjudicate) {
        (Some(_), None) => return Err("--adjudicate-share needs --adjudicate".to_string()),
        (Some(p), Some(_)) => request.adjudicate_share = p,
        (None, _) => {}
    }
    if request.values.is_none() && (scale.is_some() || keep.is_some() || copy.is_some()) {
        return Err(NEEDS_VALUES.to_string());
    }
    request.values_scale = scale.unwrap_or(1_000);
    request.disagreement_keep = keep;
    request.disagreement_copy = copy;
    proven_paired(&request)?;
    sharded(&request)?;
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

/// `FLOOR,FULL`: the percent kept at no disagreement, and the thousandths at which all are kept.
fn parse_keep(value: &str) -> Option<(u8, u16)> {
    let (floor, full) = value.split_once(',')?;
    let (floor, full) = (floor.parse::<u8>().ok()?, full.parse::<u16>().ok()?);
    (floor <= 100 && (1..=1_000).contains(&full)).then_some((floor, full))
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

#[cfg(test)]
mod tests {
    use cadence_dataset::constants::MATE_BOUND;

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

    /// The selection by disagreement is read only with values to read it from, and its two figures
    /// are held to their ranges.
    #[test]
    fn the_disagreement_flags_need_values_and_hold_their_ranges() {
        let ask = |extra: &[&str]| {
            let mut args = vec!["--manifest", "m", "--out", "o", "--shuffle-seed", "1"];
            args.extend_from_slice(extra);
            let args: Vec<String> = args.iter().map(ToString::to_string).collect();
            request_from(&args)
        };
        let plain = ask(&["--values", "v"]).expect("values alone");
        assert_eq!(plain.values_scale, 1_000);
        assert_eq!(
            (plain.disagreement_keep, plain.disagreement_copy),
            (None, None)
        );
        let flags = ["--values", "v", "--values-scale", "1737"];
        assert_eq!(ask(&flags).map(|r| r.values_scale), Ok(1_737));
        let flags = ["--values", "v", "--disagreement-keep", "25,180"];
        assert_eq!(
            ask(&flags).map(|r| r.disagreement_keep),
            Ok(Some((25, 180)))
        );
        let flags = ["--values", "v", "--disagreement-copy", "120"];
        assert_eq!(ask(&flags).map(|r| r.disagreement_copy), Ok(Some(120)));
        for alone in [
            ["--values-scale", "1737"],
            ["--disagreement-keep", "25,180"],
            ["--disagreement-copy", "120"],
        ] {
            assert!(ask(&alone).is_err_and(|e| e.contains("need --values")));
        }
        for bad in [
            ["--values-scale", "0"],
            ["--disagreement-keep", "101,180"],
            ["--disagreement-keep", "25,0"],
            ["--disagreement-keep", "25"],
            ["--disagreement-copy", "0"],
            ["--disagreement-copy", "1001"],
        ] {
            let args = ["--values", "v", bad[0], bad[1]];
            assert!(ask(&args).is_err_and(|e| e.contains("bad --")), "{bad:?}");
        }
    }

    /// The tables' proven results are read only with the score a win is held at, which stays below
    /// the mate bound, and neither is asked alone.
    #[test]
    fn the_proven_results_come_with_the_score_a_win_is_held_at() {
        let ask = |extra: &[&str]| {
            let mut args = vec!["--manifest", "m", "--out", "o", "--shuffle-seed", "1"];
            args.extend_from_slice(extra);
            let args: Vec<String> = args.iter().map(ToString::to_string).collect();
            request_from(&args)
        };
        let both = ask(&["--proven", "p", "--proven-score", "1500"]);
        assert_eq!(both.as_ref().map(|r| r.proven_score), Ok(Some(1_500)));
        assert!(both.is_ok_and(|r| r.proven.is_some()));
        let plain = ask(&[]).expect("neither");
        assert_eq!((plain.proven, plain.proven_score), (None, None));
        for alone in [["--proven", "p"], ["--proven-score", "1500"]] {
            assert!(ask(&alone).is_err_and(|e| e.contains("go together")));
        }
        let (top, past) = ((MATE_BOUND - 1).to_string(), MATE_BOUND.to_string());
        let flags = ["--proven", "p", "--proven-score", top.as_str()];
        assert_eq!(
            ask(&flags).map(|r| r.proven_score),
            Ok(Some(MATE_BOUND - 1))
        );
        for bad in ["0", "-5", past.as_str()] {
            let args = ["--proven", "p", "--proven-score", bad];
            assert!(ask(&args).is_err_and(|e| e.contains("bad --")), "{bad}");
        }
    }
}
