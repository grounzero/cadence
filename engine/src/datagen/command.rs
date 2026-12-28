// SPDX-License-Identifier: GPL-3.0-or-later

//! Picks the `cadence datagen` subcommand and runs it. `walk`, `values`, `lines` and the settings
//! of `run` read their arguments in their own files.

#[cfg(feature = "packed-datagen")]
use std::io::{self, Write};
#[cfg(feature = "packed-datagen")]
use std::path::{Path, PathBuf};
use std::process::ExitCode;
#[cfg(feature = "packed-datagen")]
use std::sync::Mutex;
#[cfg(feature = "packed-datagen")]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(feature = "packed-datagen")]
use std::thread;

#[cfg(feature = "packed-datagen")]
use cadence_dataset::durable::UNSYNCED;

#[cfg(feature = "packed-datagen")]
use super::staged::{Staged, publish, stage_name};
use super::walk::walk_from_args;
#[cfg(feature = "packed-datagen")]
use super::{
    HASH_MB, MAX_THREADS, lines, packed, panic_text, played_by, spawn_search, values, verify,
};
use crate::help;
#[cfg(feature = "packed-datagen")]
use crate::sync::unpoisoned;
#[cfg(feature = "packed-datagen")]
use crate::transposition_table::Table;
#[cfg(feature = "packed-datagen")]
use crate::version;

pub const WITHOUT_PACKED: &str =
    "this binary was built without the packed writer (feature packed-datagen)";

/// Only `Usage`, for a mistake in the command line, prints the usage after the error.
pub(super) enum Failure {
    Usage(String),
    Work(String),
}

pub fn run(args: &[String]) -> ExitCode {
    let result = match args.first().map(String::as_str) {
        Some("run") => run_from_args(&args[1..]),
        Some("repair") => repair_from_args(&args[1..]),
        Some("values") => values_from_args(&args[1..]),
        Some("verify") => verify_from_args(&args[1..]),
        Some("walk") => walk_from_args(&args[1..]),
        Some("lines") => lines_from_args(&args[1..]),
        _ => Err(Failure::Usage(
            "name run, repair, values, verify, walk or lines".to_string(),
        )),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Usage(e)) => {
            eprintln!("cadence datagen: {e}");
            eprintln!("{}", help::datagen_usage());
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
    if let Some(why) = packed::build_refusal(version::COMMIT_FULL, version::MODIFIED) {
        return Err(Failure::Work(why.to_string()));
    }
    let played = played_by(settings.net.as_deref()).map_err(Failure::Work)?;
    let build = packed::Build::this(played.sha256);
    std::fs::create_dir_all(&settings.dir)
        .map_err(|e| Failure::Work(format!("{}: {e}", settings.dir.display())))?;
    let (switches, net) = (settings.switches, played.net.as_ref());
    let player = |seed: u64, index: u32, share: u8, tt: &Table| {
        packed::play(seed, index, share, switches, tt, net)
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

/// The manifest is written last, and only once every chunk has passed, so that it never lists a
/// chunk that failed.
#[cfg(feature = "packed-datagen")]
fn verify_from_args(args: &[String]) -> Result<(), Failure> {
    let manifest = args.iter().any(|a| a == "--manifest");
    let rest: Vec<String> = args
        .iter()
        .filter(|a| *a != "--manifest")
        .cloned()
        .collect();
    let (flags, paths) = split(&rest).map_err(Failure::Usage)?;
    let (mut every, mut threads, mut net) = (None, 1, None);
    for (name, value) in &flags {
        match name.as_str() {
            "--net" => net = Some(PathBuf::from(value)),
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
    let checked = verify_paths(&paths, every, threads, net.as_deref());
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
    net: Option<&Path>,
) -> Result<Vec<verify::Summary>, String> {
    let played = played_by(net)?;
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
            let (next, results, chunks, played) = (&next, &results, &chunks, &played);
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
                    let checked = verify::chunk(path, every, &tt, played);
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
    for result in unpoisoned(results.into_inner()) {
        summaries.push(result.ok_or("a chunk was not checked")??);
    }
    Ok(summaries)
}

/// Refused while the directory holds a `.tmp`, which may be a chunk not yet closed. The file is
/// renamed into place, so that a manifest is only ever whole.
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

#[cfg(feature = "packed-datagen")]
fn lines_from_args(args: &[String]) -> Result<(), Failure> {
    lines::from_args(args)
}

#[cfg(not(feature = "packed-datagen"))]
fn lines_from_args(_: &[String]) -> Result<(), Failure> {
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

#[cfg(feature = "packed-datagen")]
type Split = (Vec<(String, String)>, Vec<String>);

#[cfg(feature = "packed-datagen")]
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

#[cfg(feature = "packed-datagen")]
pub(crate) fn number(name: &str, value: &str) -> Result<u64, String> {
    value.parse().map_err(|_| format!("bad {name} `{value}`"))
}
