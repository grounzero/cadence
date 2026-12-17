// SPDX-License-Identifier: GPL-3.0-or-later

//! One value a stored move, for chunks already written: each game replayed from its record and the
//! value taken where a move was played. A chunk is read and never changed.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

use cadence_core::generate_legal;
use cadence_core::position::Board;
use cadence_dataset::chunk::{Chunk, GameRecord, decode_move};
use cadence_dataset::durable::{self, Disk};
use cadence_dataset::sha256::sha256;
use cadence_dataset::values::{HANDCRAFTED, PROVEN, UNPROVEN, Values, values_name};

use super::verify::chunk_paths;
use super::{Failure, MAX_THREADS, number, panic_text, split};
use crate::eval;
use crate::sync::unpoisoned;
use crate::syzygy::{MAX_PROBE_LIMIT, Tables, Wdl};

/// A chunk's outcome: the note of a publish whose directory sync failed, or why it was refused.
type Written = Result<Option<String>, String>;

/// The kind of value a file holds, and the tables a proven result is read from.
#[derive(Clone, Copy)]
pub enum What<'a> {
    Handcrafted,
    Proven(&'a Tables),
}

impl What<'_> {
    fn kind(self) -> u8 {
        match self {
            What::Handcrafted => HANDCRAFTED,
            What::Proven(_) => PROVEN,
        }
    }
}

/// One value for every position a move of `record` was played from, each what `value` gives it.
fn each_position(
    record: &GameRecord,
    mut value: impl FnMut(&Board) -> Result<i16, String>,
) -> Result<Vec<i16>, String> {
    let mut board = record.start()?;
    let mut values = Vec::with_capacity(record.moves.len());
    for &(bits, _) in &record.moves {
        values.push(value(&board)?);
        let m = decode_move(&generate_legal(&board), bits)
            .ok_or_else(|| format!("move {bits:#06x} is not legal"))?;
        board.play(m);
    }
    Ok(values)
}

/// The handcrafted evaluation of every position a move of `record` was played from, from the
/// mover's side.
///
/// # Errors
///
/// A start, a random ply or a move the rules do not allow.
pub fn handcrafted(record: &GameRecord) -> Result<Vec<i16>, String> {
    each_position(record, |board| {
        i16::try_from(eval::evaluate(board))
            .map_err(|_| "an evaluation past a stored score's range".to_string())
    })
}

/// The tables' proven result for the mover at every position a move of `record` was played from,
/// `UNPROVEN` where they do not settle it.
///
/// # Errors
///
/// A start, a random ply or a move the rules do not allow.
pub fn proven(record: &GameRecord, tables: &Tables) -> Result<Vec<i16>, String> {
    proven_by(record, |board| tables.proven(board))
}

/// The same with each outcome read by `outcome`, so the values are held to it apart from a table.
fn proven_by(
    record: &GameRecord,
    outcome: impl Fn(&Board) -> Option<Wdl>,
) -> Result<Vec<i16>, String> {
    each_position(record, |board| {
        Ok(match outcome(board) {
            Some(Wdl::Win) => 1,
            Some(Wdl::Draw) => 0,
            Some(Wdl::Loss) => -1,
            None => UNPROVEN,
        })
    })
}

/// The values file's bytes for a chunk file's bytes.
///
/// # Errors
///
/// A chunk that does not read, or a game that does not replay.
pub fn encoded(chunk: &[u8], what: What) -> Result<Vec<u8>, String> {
    let read = Chunk::read(chunk)?;
    let mut games = Vec::with_capacity(read.records.len());
    for record in &read.records {
        let values = match what {
            What::Handcrafted => handcrafted(record),
            What::Proven(tables) => proven(record, tables),
        };
        match values {
            Ok(values) => games.push(values),
            Err(e) => return Err(format!("game {}: {e}", record.index)),
        }
    }
    let values = Values {
        what: what.kind(),
        chunk: sha256(chunk),
        games,
    };
    values.bytes()
}

/// `chunk`'s values written into `dir` under the chunk's name, staged beside it and renamed into
/// place, with the note of a directory sync that failed.
///
/// # Errors
///
/// A chunk that cannot be read or does not replay, or a file that cannot be written.
pub fn write(chunk: &Path, dir: &Path, what: What) -> Written {
    let shown = chunk.display();
    let bytes = fs::read(chunk).map_err(|e| format!("{shown}: {e}"))?;
    let out = encoded(&bytes, what).map_err(|e| format!("{shown}: {e}"))?;
    let Some(name) = chunk.file_name().and_then(|n| n.to_str()) else {
        return Err(format!("{shown}: a name that is not text"));
    };
    let path = dir.join(values_name(name));
    let temp = dir.join(format!("{}.tmp", values_name(name)));
    let failed = |e: io::Error| format!("{}: {e}", temp.display());
    let mut file = File::create(&temp).map_err(failed)?;
    file.write_all(&out).map_err(failed)?;
    file.sync_all().map_err(failed)?;
    drop(file);
    let published = durable::publish(&mut Disk, &temp, &path);
    let published = published.map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(published.note(&path))
}

/// Chunks taken one at a time off `next` until none is left, each one's outcome put in its place.
fn fill(
    next: &AtomicU64,
    done: &Mutex<Vec<Option<Written>>>,
    chunks: &[PathBuf],
    out: &Path,
    what: What,
) {
    loop {
        let i = usize::try_from(next.fetch_add(1, Ordering::Relaxed)).unwrap_or(usize::MAX);
        let Some(path) = chunks.get(i) else {
            return;
        };
        let written = write(path, out, what);
        unpoisoned(done.lock())[i] = Some(written);
    }
}

/// Every chunk the paths name written into `out`, in parallel, with the notes of the publishes.
fn write_all(
    paths: &[String],
    out: &Path,
    threads: usize,
    what: What,
) -> Result<Vec<String>, String> {
    let mut chunks = Vec::new();
    for path in paths {
        chunks.extend(chunk_paths(Path::new(path))?);
    }
    if chunks.is_empty() {
        return Err("no chunk to read".to_string());
    }
    fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let next = AtomicU64::new(0);
    let done = Mutex::new(vec![None; chunks.len()]);
    thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..threads.clamp(1, MAX_THREADS).min(chunks.len()) {
            let (next, done, chunks) = (&next, &done, &chunks);
            handles.push(scope.spawn(move || fill(next, done, chunks, out, what)));
        }
        for handle in handles {
            handle.join().map_err(|p| panic_text(p.as_ref()))?;
        }
        Ok::<(), String>(())
    })?;
    let mut notes = vec![format!("values {} chunks {}", out.display(), chunks.len())];
    for written in unpoisoned(done.into_inner()) {
        notes.extend(written.ok_or("a chunk was not read")??);
    }
    Ok(notes)
}

/// The tables in `paths`, refused where a file or a directory does not read or none is a table.
fn loaded(paths: &str) -> Result<Tables, String> {
    let (tables, problems) = Tables::load(paths, MAX_PROBE_LIMIT);
    if let Some(problem) = problems.first() {
        return Err(format!("--syzygy: {problem}"));
    }
    if tables.files() == 0 {
        return Err(format!("--syzygy: no table file in {paths}"));
    }
    Ok(tables)
}

/// The paths given, their values written into `--out`, and what was not examined.
pub(super) fn from_args(args: &[String]) -> Result<(), Failure> {
    let (flags, paths) = split(args).map_err(Failure::Usage)?;
    let (mut out, mut what, mut threads, mut syzygy) = (None, None, 1, None);
    for (name, value) in &flags {
        match name.as_str() {
            "--out" => out = Some(PathBuf::from(value)),
            "--what" => what = Some(value.as_str()),
            "--syzygy" => syzygy = Some(value.as_str()),
            "--threads" => {
                threads = usize::try_from(number(name, value).map_err(Failure::Usage)?)
                    .map_err(|_| Failure::Usage("bad --threads".to_string()))?;
            }
            other => return Err(Failure::Usage(format!("unknown flag {other}"))),
        }
    }
    let proving = match what {
        Some("handcrafted") => false,
        Some("proven") => true,
        _ => return Err(Failure::Usage("--what takes handcrafted or proven".into())),
    };
    if proving != syzygy.is_some() {
        return Err(Failure::Usage(
            "--syzygy DIR goes with --what proven and with nothing else".to_string(),
        ));
    }
    let Some(out) = out else {
        return Err(Failure::Usage("name --out DIR".to_string()));
    };
    if paths.is_empty() {
        return Err(Failure::Usage("name a chunk or a directory".to_string()));
    }
    let tables = syzygy.map(loaded).transpose().map_err(Failure::Usage)?;
    let what = tables.as_ref().map_or(What::Handcrafted, What::Proven);
    let notes = write_all(&paths, &out, threads, what);
    let mut stdout = io::stdout().lock();
    for note in notes.as_deref().unwrap_or_default() {
        let _ = writeln!(stdout, "{note}");
    }
    if let Some(tables) = &tables {
        let _ = writeln!(
            stdout,
            "tables {} files, probing up to {} pieces, probes answered {} failed {}",
            tables.files(),
            tables.cardinality(),
            tables.hits(),
            tables.failures()
        );
        let _ = writeln!(
            stdout,
            "  not examined: the table files against their published checksums"
        );
    }
    let _ = writeln!(
        stdout,
        "  not examined: each game's ending and its regeneration (datagen verify's)"
    );
    notes.map(|_| ()).map_err(Failure::Work)
}

#[cfg(test)]
mod tests {
    use cadence_core::chess960::dfrc_fen;
    use cadence_core::position::Board;
    use cadence_core::{generate_legal, parse_uci};
    use cadence_dataset::chunk::{GameRecord, KIND_STANDARD, STANDARD_ARRAY, encode_move};
    use cadence_dataset::values::UNPROVEN;

    use super::{handcrafted, proven_by};
    use crate::eval;
    use crate::syzygy::Wdl;

    /// A standard start and four moves, with the key and the evaluation of the position each move
    /// was played from.
    fn opening() -> (GameRecord, Vec<u64>, Vec<i16>) {
        let fen = dfrc_fen(u32::from(STANDARD_ARRAY), u32::from(STANDARD_ARRAY));
        let mut board = Board::from_fen(&fen).expect("the standard start");
        let (mut moves, mut keys, mut evaluations) = (Vec::new(), Vec::new(), Vec::new());
        for text in ["e2e4", "c7c5", "g1f3", "d7d6"] {
            let m = parse_uci(&generate_legal(&board), text).expect("legal");
            keys.push(board.key());
            evaluations.push(i16::try_from(eval::evaluate(&board)).expect("in range"));
            moves.push((encode_move(m), 0));
            board.play(m);
        }
        let record = GameRecord {
            index: 0,
            seed: 1,
            kind: KIND_STANDARD,
            white: STANDARD_ARRAY,
            black: STANDARD_ARRAY,
            plies: Vec::new(),
            moves,
            outcome: 2,
            ending: 2,
            refused: 0,
        };
        (record, keys, evaluations)
    }

    #[test]
    fn each_move_gets_the_evaluation_of_the_position_it_was_played_from() {
        let (mut record, _, expected) = opening();
        assert_eq!(handcrafted(&record), Ok(expected));
        record.moves[1].0 = record.moves[0].0;
        assert!(handcrafted(&record).is_err());
    }

    /// Each outcome is written as the mover's result and a position left unsettled as `UNPROVEN`,
    /// each read from the position its move was played from.
    #[test]
    fn each_move_gets_the_proven_result_of_the_position_it_was_played_from() {
        let (mut record, keys, _) = opening();
        let outcomes = [Some(Wdl::Win), None, Some(Wdl::Draw), Some(Wdl::Loss)];
        let by_position = |board: &Board| {
            let at = keys.iter().position(|&k| k == board.key());
            outcomes[at.expect("a position of the game")]
        };
        assert_eq!(
            proven_by(&record, by_position),
            Ok(vec![1, UNPROVEN, 0, -1])
        );
        record.moves[1].0 = record.moves[0].0;
        assert!(proven_by(&record, by_position).is_err());
    }
}
