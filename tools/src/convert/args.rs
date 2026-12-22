// SPDX-License-Identifier: GPL-3.0-or-later

//! The command line into a `Request`: the usage, the adjudication rule, the piece-keep file and
//! the seed.

use std::fs;
use std::path::{Path, PathBuf};

use cadence_dataset::constants::DECIDED_BOUND;
use cadence_dataset::seed::parse_seed;
use cadence_dataset::sha256::{hex, sha256};

use super::counts::PIECE_ROWS;
use super::{Adjudication, Request, Scale, Take};

pub(super) const USAGE: &str = "usage: cadence-tools convert [--manifest FILE]... --out DIR \
     --shuffle-seed HEX|fresh [--every 10] [--standard-share P] [--score-cap N] [--swing-cap N] \
     [--dedup] [--max-copies N] [--report-sample N] [--adjudicate WIN,PLIES,DRAW,PLIES \
     [--adjudicate-share P]] [--piece-keep FILE] [--contradiction-skip K] [--mate-score N] \
     [--values DIR [--values-scale PERMILLE] [--disagreement-keep FLOOR,FULL] \
     [--disagreement-copy N]] [--proven DIR] [--researched DIR] [--proven-score N] \
     [--binpack960 FILE [--binpack960 FILE]... --binpack960-take N --binpack960-scale q|plain] \
     [--binpack FILE [--binpack FILE]... --binpack-take N|matched] [--threads N] [--copy-shards N]";

const NEEDS_VALUES: &str =
    "--values-scale, --disagreement-keep and --disagreement-copy need --values";

const BINPACK_ALONE: &str = "--binpack and --binpack960 refuse --adjudicate, --swing-cap, \
     --piece-keep, --contradiction-skip, --values, --proven, --researched and --copy-shards above 1";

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
        researched: None,
        binpacks: Vec::new(),
        binpack_take: None,
        binpacks960: Vec::new(),
        binpack960_take: None,
        binpack960_scale: None,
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

/// A score of 1 to one under the decided scores, so a position kept at it trains as an evaluation.
fn below_decided(arg: &str, value: &str) -> Result<i16, String> {
    match value.parse::<i16>() {
        Ok(n) if (1..DECIDED_BOUND).contains(&n) => Ok(n),
        _ => Err(format!("bad {arg} `{value}`: 1 to {}", DECIDED_BOUND - 1)),
    }
}

/// `matched`, or a count of 1 or more.
fn parse_take(value: &str) -> Option<Take> {
    match value {
        "matched" => Some(Take::Matched),
        _ => match value.parse::<u64>() {
            Ok(n) if n >= 1 => Some(Take::Count(n)),
            _ => None,
        },
    }
}

/// The flags read only beside another: the tables' proven results with the score a proven win is
/// held at, and binpacks with the count of their positions kept and none of the filters that read
/// a whole game, values beside it, or a cap decided in shards.
fn paired(request: &Request) -> Result<(), String> {
    if request.proven.is_some() && request.proven_score.is_none() {
        return Err("--proven goes with --proven-score".to_string());
    }
    let decided = request.proven.is_some() || request.researched.is_some();
    if request.proven_score.is_some() && !decided {
        return Err("--proven-score goes with --proven or --researched".to_string());
    }
    if request.binpacks.is_empty() != request.binpack_take.is_none() {
        return Err("--binpack and --binpack-take go together".to_string());
    }
    let chess960 = [
        !request.binpacks960.is_empty(),
        request.binpack960_take.is_some(),
        request.binpack960_scale.is_some(),
    ];
    if chess960.contains(&true) && chess960.contains(&false) {
        return Err(
            "--binpack960, --binpack960-take and --binpack960-scale go together".to_string(),
        );
    }
    let whole_games = request.adjudicate.is_some()
        || request.swing_cap.is_some()
        || request.piece_keep.is_some()
        || request.contradiction_skip.is_some()
        || request.values.is_some()
        || request.proven.is_some()
        || request.researched.is_some()
        || request.copy_shards > 1;
    let binpacked = !request.binpacks.is_empty() || !request.binpacks960.is_empty();
    if binpacked && whole_games {
        return Err(BINPACK_ALONE.to_string());
    }
    Ok(())
}

/// One of the three flags of the Chess960 binpacks.
fn chess960_flag(request: &mut Request, arg: &str, value: &str) -> Result<(), String> {
    match arg {
        "--binpack960" => request.binpacks960.push(PathBuf::from(value)),
        "--binpack960-take" => match parse_take(value) {
            Some(Take::Count(n)) => request.binpack960_take = Some(n),
            _ => return Err(format!("bad {arg} `{value}`: 1 or more")),
        },
        _ => {
            let scale = match value {
                "q" => Scale::Q,
                "plain" => Scale::Plain,
                _ => return Err(format!("bad {arg} `{value}`: q or plain")),
            };
            request.binpack960_scale = Some(scale);
        }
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
            "--mate-score" => request.mate_score = Some(below_decided(arg, value)?),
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
            "--proven-score" => request.proven_score = Some(below_decided(arg, value)?),
            "--researched" => request.researched = Some(PathBuf::from(value)),
            "--binpack" => request.binpacks.push(PathBuf::from(value)),
            "--binpack-take" => request.binpack_take = Some(parse_take(value).ok_or_else(bad)?),
            "--binpack960" | "--binpack960-take" | "--binpack960-scale" => {
                chess960_flag(&mut request, arg, value)?;
            }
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
    paired(&request)?;
    sharded(&request)?;
    if request.manifests.is_empty() && request.binpacks960.is_empty() {
        return Err("--manifest is required, or --binpack960 in its place".to_string());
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
    use cadence_dataset::constants::DECIDED_BOUND;

    use super::{Scale, Take, request_from};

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

    /// A mate's ceiling stays below the decided scores, so a mate kept at it trains as an evaluation
    /// and is not dropped as a decided score.
    #[test]
    fn the_mate_score_stays_below_the_decided_scores() {
        let ask = |n: i16| {
            let n = n.to_string();
            let mut args = vec!["--manifest", "m", "--out", "o", "--shuffle-seed", "1"];
            args.extend_from_slice(&["--mate-score", n.as_str()]);
            let args: Vec<String> = args.iter().map(ToString::to_string).collect();
            request_from(&args).map(|r| r.mate_score)
        };
        assert_eq!(ask(DECIDED_BOUND - 1), Ok(Some(DECIDED_BOUND - 1)));
        assert!(ask(DECIDED_BOUND).is_err_and(|e| e.contains("1 to 31486")));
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
            assert!(ask(&alone).is_err_and(|e| e.contains("goes with --pro")));
        }
        let researched = ask(&["--researched", "r", "--proven-score", "1500"]);
        assert_eq!(researched.map(|r| r.proven_score), Ok(Some(1_500)));
        let researched = ask(&["--researched", "r"]).expect("alone");
        assert_eq!(researched.researched, Some("r".into()));
        let top = (DECIDED_BOUND - 1).to_string();
        let past = DECIDED_BOUND.to_string();
        let flags = ["--proven", "p", "--proven-score", top.as_str()];
        assert_eq!(
            ask(&flags).map(|r| r.proven_score),
            Ok(Some(DECIDED_BOUND - 1))
        );
        for bad in ["0", "-5", past.as_str()] {
            let args = ["--proven", "p", "--proven-score", bad];
            assert!(ask(&args).is_err_and(|e| e.contains("bad --")), "{bad}");
        }
    }

    /// Binpacks come with a count to keep, a number or `matched`, and refuse the filters that read
    /// a whole game or values beside it.
    #[test]
    fn binpacks_come_with_a_count_and_without_the_whole_game_filters() {
        let ask = |extra: &[&str]| {
            let mut args = vec!["--manifest", "m", "--out", "o", "--shuffle-seed", "1"];
            args.extend_from_slice(extra);
            let args: Vec<String> = args.iter().map(ToString::to_string).collect();
            request_from(&args)
        };
        let flags = ["--binpack", "b", "--binpack-take", "matched"];
        assert_eq!(ask(&flags).map(|r| r.binpack_take), Ok(Some(Take::Matched)));
        let flags = ["--binpack", "b", "--binpack", "c", "--binpack-take", "7"];
        let both = ask(&flags).expect("two files");
        assert_eq!(both.binpacks.len(), 2);
        assert_eq!(both.binpack_take, Some(Take::Count(7)));
        for alone in [["--binpack", "b"], ["--binpack-take", "7"]] {
            assert!(ask(&alone).is_err_and(|e| e.contains("go together")));
        }
        for bad in ["0", "-1", "some"] {
            let args = ["--binpack", "b", "--binpack-take", bad];
            assert!(ask(&args).is_err_and(|e| e.contains("bad --")), "{bad}");
        }
        for other in [
            ["--swing-cap", "900"],
            ["--values", "v"],
            ["--researched", "r"],
            ["--copy-shards", "2"],
        ] {
            let mut args = vec!["--binpack", "b", "--binpack-take", "7"];
            args.extend_from_slice(&other);
            assert!(
                ask(&args).is_err_and(|e| e.contains("--binpack960 refuse")),
                "{other:?}"
            );
        }
    }

    /// Chess960 binpacks come with a count, refuse the whole-game filters as binpacks do, and may
    /// stand in for the manifests.
    #[test]
    fn chess960_binpacks_come_with_a_count_and_may_stand_in_for_the_games() {
        fn with<'a>(extra: &[&'a str]) -> Vec<&'a str> {
            [&["--out", "o", "--shuffle-seed", "1"][..], extra].concat()
        }
        let ask = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(ToString::to_string).collect();
            request_from(&args)
        };
        let base = with(&[]);
        let read = [
            "--binpack960",
            "c",
            "--binpack960-take",
            "9",
            "--binpack960-scale",
        ];
        let alone = ask(&with(&[&read[..], &["plain"]].concat())).expect("alone");
        assert_eq!(alone.binpacks960.len(), 1);
        assert_eq!(alone.binpack960_take, Some(9));
        assert_eq!(alone.binpack960_scale, Some(Scale::Plain));
        assert_eq!(alone.manifests, [] as [std::path::PathBuf; 0]);
        let beside = [
            &read[..],
            &["q", "--binpack", "b", "--binpack-take", "matched"],
        ]
        .concat();
        let both = ask(&with(&beside)).expect("beside the standard ones");
        assert_eq!(both.binpack960_scale, Some(Scale::Q));
        assert_eq!(both.binpack_take, Some(Take::Matched));
        assert!(ask(&base).is_err_and(|e| e.contains("--manifest is required")));
        for short in 1..read.len() {
            let args = with(&read[..short]);
            assert!(ask(&args).is_err(), "{short}");
        }
        let without = with(&["--binpack960", "c", "--binpack960-take", "9"]);
        assert!(ask(&without).is_err_and(|e| e.contains("go together")));
        for bad in ["0", "matched", "some"] {
            let args = with(&["--binpack960", "c", "--binpack960-take", bad]);
            assert!(ask(&args).is_err_and(|e| e.contains("bad --")), "{bad}");
        }
        assert!(ask(&with(&[&read[..], &["cp"]].concat())).is_err_and(|e| e.contains("q or")));
        let refused = [&read[..], &["q", "--values", "v"]].concat();
        assert!(ask(&with(&refused)).is_err_and(|e| e.contains("--binpack960 refuse")));
    }
}
