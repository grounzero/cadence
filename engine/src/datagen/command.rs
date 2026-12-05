// SPDX-License-Identifier: GPL-3.0-or-later

//! `cadence datagen`'s command line: the usage, each subcommand's arguments and its run, and the manifest.

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Write};
use std::path::Path;
use std::process::ExitCode;
#[cfg(feature = "packed-datagen")]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(feature = "packed-datagen")]
use std::sync::{LockResult, Mutex, PoisonError};
#[cfg(feature = "packed-datagen")]
use std::thread;
use std::time::Instant;

use cadence_dataset::durable::UNSYNCED;

use super::staged::{Staged, distinct, publish, stage_name};
use super::walk::walk_from_args;
#[cfg(feature = "packed-datagen")]
use super::{HASH_MB, packed, panic_text, spawn_search, values, verify};
use super::{HOLDOUT_EVERY, MAX_THREADS, extract, generate};
#[cfg(feature = "packed-datagen")]
use crate::tt::Table;
use crate::version::VERSION;

/// Each lock here guards plain values, which no panic can leave half-written.
#[cfg(feature = "packed-datagen")]
pub(super) fn unpoisoned<T>(result: LockResult<T>) -> T {
    result.unwrap_or_else(PoisonError::into_inner)
}

pub(super) const USAGE: &str = "usage: cadence datagen play --games N --seed S [--threads N] [--out PATH]\n       \
     cadence datagen extract <games> --train PATH --holdout PATH [--every N]\n       \
     cadence datagen run --out DIR --run-seed HEX|fresh [--threads N] [--chunk-games N] \
     [--standard-share P] [--stand-pat fail-hard|fail-soft] [--host NAME] (packed-datagen \
     feature)\n       \
     cadence datagen repair CHUNK.tmp (packed-datagen feature)\n       \
     cadence datagen values PATH... --what handcrafted --out DIR [--threads N] \
     (packed-datagen feature)\n       \
     cadence datagen verify PATH... [--replay 1/N] [--threads N] [--manifest] (packed-datagen \
     feature)\n       \
     cadence datagen walk [--nodes N] [--stand-pat fail-hard|fail-soft] [--handcrafted] \
     < LINES\n\
     --threads is cut to the number of games and to 256";

/// What a build without the packed writer answers `run` and `repair` with.
pub const WITHOUT_PACKED: &str =
    "this binary was built without the packed writer (feature packed-datagen)";

/// Only a command line that does not parse is answered with the usage.
pub(super) enum Failure {
    Usage(String),
    Work(String),
}

#[must_use]
pub fn run(args: &[String]) -> ExitCode {
    let result = match args.first().map(String::as_str) {
        Some("play") => play_from_args(&args[1..]),
        Some("extract") => extract_from_args(&args[1..]),
        Some("run") => run_from_args(&args[1..]),
        Some("repair") => repair_from_args(&args[1..]),
        Some("values") => values_from_args(&args[1..]),
        Some("verify") => verify_from_args(&args[1..]),
        Some("walk") => walk_from_args(&args[1..]),
        _ => Err(Failure::Usage(
            "name play, extract, run, repair, values, verify or walk".to_string(),
        )),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Usage(e)) => {
            eprintln!("cadence datagen: {e}");
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
        Err(Failure::Work(e)) => {
            eprintln!("cadence datagen: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(feature = "packed-datagen")]
fn run_from_args(args: &[String]) -> Result<(), Failure> {
    let settings = packed::settings_from_args(args).map_err(Failure::Usage)?;
    let build = packed::Build::this();
    if let Some(why) = packed::build_refusal(&build.commit_full, build.modified) {
        return Err(Failure::Work(why.to_string()));
    }
    let net = packed::shipped_net().map_err(Failure::Work)?;
    std::fs::create_dir_all(&settings.dir)
        .map_err(|e| Failure::Work(format!("{}: {e}", settings.dir.display())))?;
    let fail_soft = settings.stand_pat_fail_soft;
    let player = |seed: u64, index: u32, share: u8, tt: &Table| {
        packed::play(seed, index, share, fail_soft, tt, net.as_ref())
    };
    let written = packed::run(&settings, &build, &player);
    if let Ok(written) = &written {
        println!(
            "stopped: chunks {} games uniform {} standard {}",
            written.chunks, written.games[0], written.games[1]
        );
    }
    if let Some(spot) = UNSYNCED {
        println!("  not examined: {spot}");
    }
    written.map(|_| ()).map_err(Failure::Work)
}

#[cfg(feature = "packed-datagen")]
fn repair_from_args(args: &[String]) -> Result<(), Failure> {
    let [tmp] = args else {
        return Err(Failure::Usage("name one CHUNK.tmp".to_string()));
    };
    let report = packed::repair(Path::new(tmp)).map_err(Failure::Work);
    println!(
        "  not examined: the games themselves (repair checks lengths and CRCs; verify replays)"
    );
    if let Some(spot) = UNSYNCED {
        println!("  not examined: {spot}");
    }
    println!("{}", report?);
    Ok(())
}

/// The paths given, chunks checked in parallel, the report and what was not examined, and with
/// `--manifest` the directory's manifest written last, only when every chunk in it passed.
#[cfg(feature = "packed-datagen")]
fn verify_from_args(args: &[String]) -> Result<(), Failure> {
    let manifest = args.iter().any(|a| a == "--manifest");
    let rest: Vec<String> = args
        .iter()
        .filter(|a| *a != "--manifest")
        .cloned()
        .collect();
    let (flags, paths) = split(&rest).map_err(Failure::Usage)?;
    let (mut every, mut threads) = (None, 1);
    for (name, value) in &flags {
        match name.as_str() {
            "--replay" => {
                let n = value.strip_prefix("1/").and_then(|n| n.parse::<u32>().ok());
                every = Some(
                    n.filter(|&n| n > 0)
                        .ok_or_else(|| Failure::Usage(format!("bad --replay `{value}`: 1/N")))?,
                );
            }
            "--threads" => {
                threads = usize::try_from(number(name, value).map_err(Failure::Usage)?)
                    .map_err(|_| Failure::Usage("bad --threads".to_string()))?;
            }
            other => return Err(Failure::Usage(format!("unknown flag {other}"))),
        }
    }
    if paths.is_empty() {
        return Err(Failure::Usage("name a chunk or a directory".to_string()));
    }
    if manifest && (paths.len() != 1 || !Path::new(&paths[0]).is_dir()) {
        return Err(Failure::Usage("--manifest takes one directory".to_string()));
    }
    let checked = verify_paths(&paths, every, threads);
    let mut stdout = io::stdout().lock();
    let mut unexamined = vec![
        "chunks in paths not given (verify reads only the paths it is given)".to_string(),
        match every {
            None => {
                "the regeneration of every game (--replay 1/N regenerates a sample)".to_string()
            }
            Some(n) => {
                format!("games outside the --replay 1/{n} sample, game 0 of a chunk always in it")
            }
        },
    ];
    if let (true, Some(spot)) = (manifest, UNSYNCED) {
        unexamined.push(spot.to_string());
    }
    let summaries = match checked {
        Ok(summaries) => summaries,
        Err(e) => {
            for spot in &unexamined {
                let _ = writeln!(stdout, "  not examined: {spot}");
            }
            return Err(Failure::Work(e));
        }
    };
    let _ = write!(stdout, "{}", verify::report(&summaries));
    for spot in &unexamined {
        let _ = writeln!(stdout, "  not examined: {spot}");
    }
    if manifest {
        let dir = Path::new(&paths[0]);
        let notes = write_manifest(dir, &summaries).map_err(Failure::Work)?;
        let _ = writeln!(stdout, "manifest {}", dir.join("MANIFEST.tsv").display());
        for note in notes {
            let _ = writeln!(stdout, "{note}");
        }
    }
    Ok(())
}

#[cfg(feature = "packed-datagen")]
fn verify_paths(
    paths: &[String],
    every: Option<u32>,
    threads: usize,
) -> Result<Vec<verify::Summary>, String> {
    let net = packed::shipped_net()?;
    let mut chunks = Vec::new();
    for path in paths {
        chunks.extend(verify::chunk_paths(Path::new(path))?);
    }
    if chunks.is_empty() {
        return Err("no chunk to verify".to_string());
    }
    let next = AtomicU64::new(0);
    let results = Mutex::new(vec![None; chunks.len()]);
    thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..threads.clamp(1, MAX_THREADS).min(chunks.len()) {
            let (next, results, chunks, net) = (&next, &results, &chunks, net.as_ref());
            handles.push(spawn_search(scope, move || {
                let Some(tt) = Table::new(HASH_MB) else {
                    return Err("a table could not be allocated".to_string());
                };
                loop {
                    let i =
                        usize::try_from(next.fetch_add(1, Ordering::Relaxed)).unwrap_or(usize::MAX);
                    let Some(path) = chunks.get(i) else {
                        return Ok(());
                    };
                    let checked = verify::chunk(path, every, &tt, net);
                    unpoisoned(results.lock())[i] = Some(checked);
                }
            }));
        }
        for handle in handles {
            let joined = handle.map_err(|e| e.to_string())?.join();
            joined.map_err(|payload| panic_text(payload.as_ref()))??;
        }
        Ok::<(), String>(())
    })?;
    let mut summaries = Vec::new();
    for result in results.into_inner().unwrap_or_else(PoisonError::into_inner) {
        summaries.push(result.ok_or("a chunk was not checked")??);
    }
    Ok(summaries)
}

/// Refused beside a `.tmp`, staged, and renamed into place, so a manifest is only ever whole.
#[cfg(feature = "packed-datagen")]
fn write_manifest(dir: &Path, summaries: &[verify::Summary]) -> Result<Vec<String>, String> {
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let name = entry.map_err(|e| e.to_string())?.file_name();
        if Path::new(&name).extension().is_some_and(|e| e == "tmp") {
            return Err(format!(
                "{} holds {}; repair it and verify again",
                dir.display(),
                name.to_string_lossy()
            ));
        }
    }
    let text = verify::manifest(summaries)?;
    let path = dir.join("MANIFEST.tsv");
    let mut stage = Staged::create(&path, stage_name(&path)?)?;
    stage
        .write_all(text.as_bytes())
        .map_err(|e| e.to_string())?;
    publish(vec![stage])
}

#[cfg(not(feature = "packed-datagen"))]
fn verify_from_args(_: &[String]) -> Result<(), Failure> {
    Err(Failure::Work(WITHOUT_PACKED.to_string()))
}

#[cfg(feature = "packed-datagen")]
fn values_from_args(args: &[String]) -> Result<(), Failure> {
    values::from_args(args)
}

#[cfg(not(feature = "packed-datagen"))]
fn values_from_args(_: &[String]) -> Result<(), Failure> {
    Err(Failure::Work(WITHOUT_PACKED.to_string()))
}

#[cfg(not(feature = "packed-datagen"))]
fn run_from_args(_: &[String]) -> Result<(), Failure> {
    Err(Failure::Work(WITHOUT_PACKED.to_string()))
}

#[cfg(not(feature = "packed-datagen"))]
fn repair_from_args(_: &[String]) -> Result<(), Failure> {
    Err(Failure::Work(WITHOUT_PACKED.to_string()))
}

type Split = (Vec<(String, String)>, Vec<String>);

pub(crate) fn split(args: &[String]) -> Result<Split, String> {
    let (mut flags, mut rest) = (Vec::new(), Vec::new());
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if arg.starts_with("--") {
            let value = it.next().ok_or_else(|| format!("{arg} takes a value"))?;
            flags.push((arg.clone(), value.clone()));
        } else {
            rest.push(arg.clone());
        }
    }
    Ok((flags, rest))
}

pub(crate) fn number(name: &str, value: &str) -> Result<u64, String> {
    value.parse().map_err(|_| format!("bad {name} `{value}`"))
}

struct PlayArgs {
    games: u64,
    seed: u64,
    threads: usize,
    path: Option<String>,
}

fn play_args(args: &[String]) -> Result<PlayArgs, String> {
    let (flags, rest) = split(args)?;
    if let Some(extra) = rest.first() {
        return Err(format!("unexpected argument {extra}"));
    }
    let (mut games, mut seed, mut threads, mut path) = (None, None, 1, None);
    for (name, value) in &flags {
        match name.as_str() {
            "--games" => games = Some(number(name, value)?),
            "--seed" => seed = Some(number(name, value)?),
            "--threads" => {
                threads = usize::try_from(number(name, value)?).map_err(|_| "bad --threads")?;
            }
            "--out" => path = Some(value.clone()),
            other => return Err(format!("unknown flag {other}")),
        }
    }
    Ok(PlayArgs {
        games: games.ok_or("--games is required")?,
        seed: seed
            .ok_or("--seed is required: a run without one repeats every other run's games")?,
        threads,
        path,
    })
}

fn play_from_args(args: &[String]) -> Result<(), Failure> {
    let args = play_args(args).map_err(Failure::Usage)?;
    play_to(&args).map_err(Failure::Work)
}

fn play_to(args: &PlayArgs) -> Result<(), String> {
    let PlayArgs {
        games,
        seed,
        threads,
        ref path,
    } = *args;
    if threads > MAX_THREADS {
        eprintln!("cadence datagen: --threads {threads} is cut to {MAX_THREADS}");
    }
    let mut staged = match path.as_deref().map(Path::new) {
        Some(out) => Some(Staged::create(out, stage_name(out)?)?),
        None => None,
    };
    let mut stdout = BufWriter::new(io::stdout().lock());
    let out: &mut dyn Write = match &mut staged {
        Some(file) => file,
        None => &mut stdout,
    };
    let start = Instant::now();
    let mut progress = |written: u64| {
        if written.is_multiple_of(100) || written == games {
            let secs = start.elapsed().as_secs_f64();
            #[expect(clippy::cast_precision_loss, reason = "a game count is far below 2^52")]
            let rate = written as f64 / secs.max(1e-9);
            eprintln!("games {written}/{games} seconds {secs:.1} games-per-second {rate:.2}");
        }
    };
    generate(seed, games, threads, out, &mut progress).map_err(|e| e.to_string())?;
    let notes = staged.map_or(Ok(Vec::new()), |stage| publish(vec![stage]))?;
    for note in notes {
        eprintln!("cadence datagen: {note}");
    }
    Ok(())
}

fn extract_from_args(args: &[String]) -> Result<(), Failure> {
    let (input, train, holdout, every) = extract_args(args).map_err(Failure::Usage)?;
    let extracted = extract_to(
        Path::new(&input),
        Path::new(&train),
        Path::new(&holdout),
        every,
        &mut io::stdout().lock(),
    );
    if extracted.is_err() {
        let mut stdout = io::stdout().lock();
        for spot in not_examined(None) {
            let _ = writeln!(stdout, "  not examined: {spot}");
        }
    }
    extracted.map_err(Failure::Work)
}

/// What an extraction did not look at, said on every run however it ended.
fn not_examined(stats: Option<&extract::Stats>) -> Vec<String> {
    let mut spots = vec!["duplicates in files not given (extract reads one input)".to_string()];
    spots.extend(UNSYNCED.map(str::to_string));
    let foreign: Vec<&str> = stats
        .into_iter()
        .flat_map(|stats| stats.versions.iter().map(String::as_str))
        .filter(|&version| version != VERSION)
        .collect();
    if !foreign.is_empty() {
        spots.push(format!(
            "the seed claims of runs from another build, {} (only this build's games replay)",
            foreign.join(" ")
        ));
    }
    spots
}

fn extract_args(args: &[String]) -> Result<(String, String, String, u64), String> {
    let (flags, rest) = split(args)?;
    let [input] = &rest[..] else {
        return Err("name one record file".to_string());
    };
    let (mut train, mut holdout, mut every) = (None, None, HOLDOUT_EVERY);
    for (name, value) in &flags {
        match name.as_str() {
            "--train" => train = Some(value.clone()),
            "--holdout" => holdout = Some(value.clone()),
            "--every" => every = number(name, value)?,
            other => return Err(format!("unknown flag {other}")),
        }
    }
    let train = train.ok_or("--train is required")?;
    let holdout = holdout.ok_or("--holdout is required")?;
    Ok((input.clone(), train, holdout, every))
}

/// The report is written before the outputs are published, so a failure exits with nothing
/// published; `report` is the destination, so a test can make it fail.
pub(super) fn extract_to(
    input: &Path,
    train_path: &Path,
    holdout_path: &Path,
    every: u64,
    report: &mut dyn Write,
) -> Result<(), String> {
    let (train_temp, holdout_temp) = (stage_name(train_path)?, stage_name(holdout_path)?);
    distinct(&[
        input,
        train_path,
        holdout_path,
        train_temp.as_path(),
        holdout_temp.as_path(),
    ])?;
    let file = File::open(input).map_err(|e| format!("{}: {e}", input.display()))?;
    let mut train = Staged::create(train_path, train_temp)?;
    let mut holdout = Staged::create(holdout_path, holdout_temp)?;
    let stats = extract::extract(BufReader::new(file), &mut train, &mut holdout, every)?;
    let mut text = Vec::new();
    stats.report(&mut text).map_err(|e| e.to_string())?;
    for spot in not_examined(Some(&stats)) {
        writeln!(text, "  not examined: {spot}").map_err(|e| e.to_string())?;
    }
    if report
        .write_all(&text)
        .and_then(|()| report.flush())
        .is_err()
    {
        return Err("the report could not be written; nothing was published".to_string());
    }
    for note in publish(vec![train, holdout])? {
        let _ = writeln!(report, "{note}");
    }
    Ok(())
}
