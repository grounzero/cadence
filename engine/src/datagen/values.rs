// SPDX-License-Identifier: GPL-3.0-or-later

//! One value a stored move, for chunks already written: each game replayed from its record and the
//! value taken where a move was played. A chunk is read and never changed.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::thread;

use cadence_core::chess960::dfrc_fen;
use cadence_core::generate_legal;
use cadence_core::position::Board;
use cadence_dataset::chunk::{Chunk, GameRecord, decode_move};
use cadence_dataset::durable::{self, Disk};
use cadence_dataset::sha256::sha256;
use cadence_dataset::values::{HANDCRAFTED, Values, values_name};

use super::verify::chunk_paths;
use super::{Failure, MAX_THREADS, number, panic_text, split, unpoisoned};
use crate::eval;

/// A chunk's outcome: the note of a publish whose directory sync failed, or why it was refused.
type Written = Result<Option<String>, String>;

/// The handcrafted evaluation of every position a move of `record` was played from, from the
/// mover's side.
///
/// # Errors
///
/// A start, a random ply or a move the rules do not allow.
pub fn handcrafted(record: &GameRecord) -> Result<Vec<i16>, String> {
    let fen = dfrc_fen(u32::from(record.white), u32::from(record.black));
    let mut board = Board::from_fen(&fen).map_err(|e| format!("{fen}: {e:?}"))?;
    for &bits in &record.plies {
        let m = decode_move(&generate_legal(&board), bits)
            .ok_or_else(|| format!("random ply {bits:#06x} is not legal"))?;
        board.play(m);
    }
    let mut values = Vec::with_capacity(record.moves.len());
    for &(bits, _) in &record.moves {
        let Ok(value) = i16::try_from(eval::evaluate(&board)) else {
            return Err("an evaluation past a stored score's range".to_string());
        };
        values.push(value);
        let m = decode_move(&generate_legal(&board), bits)
            .ok_or_else(|| format!("move {bits:#06x} is not legal"))?;
        board.play(m);
    }
    Ok(values)
}

/// The values file's bytes for a chunk file's bytes.
///
/// # Errors
///
/// A chunk that does not read, or a game that does not replay.
pub fn encoded(chunk: &[u8]) -> Result<Vec<u8>, String> {
    let read = Chunk::read(chunk)?;
    let mut games = Vec::with_capacity(read.records.len());
    for record in &read.records {
        match handcrafted(record) {
            Ok(values) => games.push(values),
            Err(e) => return Err(format!("game {}: {e}", record.index)),
        }
    }
    let values = Values {
        what: HANDCRAFTED,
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
pub fn write(chunk: &Path, dir: &Path) -> Written {
    let shown = chunk.display();
    let bytes = fs::read(chunk).map_err(|e| format!("{shown}: {e}"))?;
    let out = encoded(&bytes).map_err(|e| format!("{shown}: {e}"))?;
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
fn fill(next: &AtomicU64, done: &Mutex<Vec<Option<Written>>>, chunks: &[PathBuf], out: &Path) {
    loop {
        let i = usize::try_from(next.fetch_add(1, Ordering::Relaxed)).unwrap_or(usize::MAX);
        let Some(path) = chunks.get(i) else {
            return;
        };
        let written = write(path, out);
        unpoisoned(done.lock())[i] = Some(written);
    }
}

/// Every chunk the paths name written into `out`, in parallel, with the notes of the publishes.
fn write_all(paths: &[String], out: &Path, threads: usize) -> Result<Vec<String>, String> {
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
            handles.push(scope.spawn(move || fill(next, done, chunks, out)));
        }
        for handle in handles {
            handle.join().map_err(|p| panic_text(p.as_ref()))?;
        }
        Ok::<(), String>(())
    })?;
    let mut notes = vec![format!("values {} chunks {}", out.display(), chunks.len())];
    for written in done.into_inner().unwrap_or_else(PoisonError::into_inner) {
        notes.extend(written.ok_or("a chunk was not read")??);
    }
    Ok(notes)
}

/// The paths given, their values written into `--out`, and what was not examined.
pub(super) fn from_args(args: &[String]) -> Result<(), Failure> {
    let (flags, paths) = split(args).map_err(Failure::Usage)?;
    let (mut out, mut what, mut threads) = (None, None, 1);
    for (name, value) in &flags {
        match name.as_str() {
            "--out" => out = Some(PathBuf::from(value)),
            "--what" => what = Some(value.as_str()),
            "--threads" => {
                threads = usize::try_from(number(name, value).map_err(Failure::Usage)?)
                    .map_err(|_| Failure::Usage("bad --threads".to_string()))?;
            }
            other => return Err(Failure::Usage(format!("unknown flag {other}"))),
        }
    }
    if what != Some("handcrafted") {
        return Err(Failure::Usage("--what takes handcrafted".to_string()));
    }
    let Some(out) = out else {
        return Err(Failure::Usage("name --out DIR".to_string()));
    };
    if paths.is_empty() {
        return Err(Failure::Usage("name a chunk or a directory".to_string()));
    }
    let notes = write_all(&paths, &out, threads);
    let mut stdout = io::stdout().lock();
    for note in notes.as_deref().unwrap_or_default() {
        let _ = writeln!(stdout, "{note}");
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

    use super::handcrafted;
    use crate::eval;

    #[test]
    fn each_move_gets_the_evaluation_of_the_position_it_was_played_from() {
        let fen = dfrc_fen(u32::from(STANDARD_ARRAY), u32::from(STANDARD_ARRAY));
        let mut board = Board::from_fen(&fen).expect("the standard start");
        let (mut moves, mut expected) = (Vec::new(), Vec::new());
        for text in ["e2e4", "c7c5", "g1f3", "d7d6"] {
            let m = parse_uci(&generate_legal(&board), text).expect("legal");
            let value = i16::try_from(eval::evaluate(&board)).expect("in range");
            expected.push(value);
            moves.push((encode_move(m), 0));
            board.play(m);
        }
        let mut record = GameRecord {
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
        assert_eq!(handcrafted(&record), Ok(expected));
        record.moves[1].0 = record.moves[0].0;
        assert!(handcrafted(&record).is_err());
    }
}
