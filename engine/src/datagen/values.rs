// SPDX-License-Identifier: GPL-3.0-or-later

//! Works out one value for each stored move of chunks already written, by playing every game
//! through from its record. The values go into files of their own, and a chunk is never changed.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

use cadence_core::position::Board;
use cadence_core::{Move, generate_legal};
use cadence_dataset::chunk::{Chunk, GameRecord, Header, NO_SCORE, decode_move};
use cadence_dataset::durable::{self, Disk};
use cadence_dataset::filter::dropped;
use cadence_dataset::sha256::{hex, sha256};
use cadence_dataset::values::{
    DECIDED_LOSS, DECIDED_WIN, HANDCRAFTED, PROVEN, RESEARCHED, UNPROVEN, UNSEARCHED, Values,
    values_name,
};
use cadence_nnue::AnyNetwork;

use super::game::{self, Switches};
use super::verify::{built_here, chunk_paths};
use super::{Failure, HASH_MB, MAX_THREADS, Played, number, panic_text, played_by, split};
use crate::eval;
use crate::position::Position;
use crate::score::{self, Score};
use crate::search::search_thread;
use crate::sync::unpoisoned;
use crate::syzygy::{MAX_PROBE_LIMIT, Tables, Wdl};
use crate::transposition_table::Table;

/// The note of a file whose directory could not be synced, or why the chunk was refused.
type Written = Result<Option<String>, String>;

/// How many pieces a position must have to be searched again.
const FEWEST: u32 = 6;
const MOST: u32 = 9;

const WHAT: &str = "--what takes handcrafted, proven or researched";
const NODE_COUNT: &str = "--nodes takes a count above zero";

/// Which value a file holds, with the tables a proven result or a re-search reads and the net a
/// re-search plays with. A re-search may also name a node count to take in place of each chunk's.
#[derive(Clone, Copy)]
pub enum What<'a> {
    Handcrafted,
    Proven(&'a Tables),
    Researched(&'a Tables, &'a Played, Option<u64>),
}

impl What<'_> {
    fn kind(self) -> u8 {
        match self {
            What::Handcrafted => HANDCRAFTED,
            What::Proven(_) => PROVEN,
            What::Researched(..) => RESEARCHED,
        }
    }
}

/// The value is taken before the move is played, so it belongs to the position the move was played
/// from.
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

/// Each evaluation is from the side to move's point of view.
///
/// # Errors
///
/// A start, a random ply or a move the rules do not allow.
pub fn handcrafted(record: &GameRecord) -> Result<Vec<i16>, String> {
    each_position(record, |board| {
        i16::try_from(score::value(eval::evaluate(board)))
            .map_err(|_| "an evaluation past a stored score's range".to_string())
    })
}

/// 1 for a win, 0 for a draw and -1 for a loss, each for the side to move, and `UNPROVEN` where the
/// tables do not settle the position.
///
/// # Errors
///
/// A start, a random ply or a move the rules do not allow.
pub fn proven(record: &GameRecord, tables: &Tables) -> Result<Vec<i16>, String> {
    proven_by(record, |board| tables.proven(board))
}

/// `outcome` is passed in so that a test can check the values without any table files.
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

fn kept(ply: usize, in_check: bool, noisy: bool, score: i16) -> bool {
    let stored = (score != NO_SCORE).then_some(i32::from(score));
    dropped(ply, in_check, noisy, stored).is_none()
}

fn to_search(ply: usize, pieces: u32, in_check: bool, noisy: bool, score: i16) -> bool {
    (FEWEST..=MOST).contains(&pieces) && kept(ply, in_check, noisy, score)
}

/// For each move, also says whether the position it was played from is to be searched again. With
/// `every` set that is each position the filter keeps, whatever its pieces.
fn chosen(record: &GameRecord, every: bool) -> Result<(Vec<Move>, Vec<bool>), String> {
    let mut board = record.start()?;
    let (mut moves, mut wanted) = (Vec::new(), Vec::new());
    for (ply, &(bits, score)) in record.moves.iter().enumerate() {
        let m = decode_move(&generate_legal(&board), bits)
            .ok_or_else(|| format!("move {bits:#06x} is not legal"))?;
        let pieces = board.occupied().count();
        let (check, noisy) = (board.in_check(), m.is_noisy());
        let again = if every {
            kept(ply, check, noisy, score)
        } else {
            to_search(ply, pieces, check, noisy, score)
        };
        wanted.push(again);
        moves.push(m);
        board.play(m);
    }
    Ok((moves, wanted))
}

fn stored(score: Option<Score>) -> i16 {
    match score {
        None => UNSEARCHED,
        Some(s) if score::is_decisive(s) && s > score::DRAW => DECIDED_WIN,
        Some(s) if score::is_decisive(s) => DECIDED_LOSS,
        Some(s) => i16::try_from(score::value(s)).unwrap_or(UNSEARCHED),
    }
}

/// Runs datagen's search again, now with `tables`, at the positions of 6 to 9 pieces that the
/// filter keeps, or at every kept position where `every` is set. `switches` must be the chunk's
/// own, and `nodes` too unless a label from a longer search is what is wanted.
///
/// # Errors
///
/// A start, a random ply or a move the rules do not allow.
pub fn researched(
    record: &GameRecord,
    (tables, net): (&Tables, Option<&AnyNetwork>),
    (nodes, switches, every): (u64, Switches, bool),
    tt: &Table,
) -> Result<Vec<i16>, String> {
    let (moves, wanted) = chosen(record, every)?;
    let mut position = Position::scored_by(record.start()?, net.cloned());
    let lines = (moves.as_slice(), wanted.as_slice());
    let found = game::research(&mut position, lines, (nodes, switches), tt, tables);
    Ok(found.into_iter().map(stored).collect())
}

/// The chunk's own settings and net must be this run's, because a search with any others would not
/// be the chunk's search again.
fn researchable(header: &Header, net: [u8; 32]) -> Result<(), String> {
    built_here(header, net)?;
    if header.net_sha256 == net {
        return Ok(());
    }
    let (named, loaded) = (hex(&header.net_sha256), hex(&net));
    Err(format!(
        "the chunk's network is {named} and the one loaded {loaded}"
    ))
}

/// `tt` is needed only for a re-search.
///
/// # Errors
///
/// A chunk that does not read, a game that does not replay, or for a re-search a chunk made with
/// other settings or another net.
pub fn encoded(chunk: &[u8], what: What, tt: Option<&Table>) -> Result<Vec<u8>, String> {
    let read = Chunk::read(chunk)?;
    if let What::Researched(_, played, _) = what {
        researchable(&read.header, played.sha256)?;
    }
    let switches = Switches {
        stand_pat_fail_soft: read.header.stand_pat_fail_soft == 1,
        table_margins: read.header.table_margins == 1,
    };
    let nodes = u64::from(read.header.nodes);
    let mut games = Vec::with_capacity(read.records.len());
    for record in &read.records {
        let values = match what {
            What::Handcrafted => handcrafted(record),
            What::Proven(tables) => proven(record, tables),
            What::Researched(tables, played, named) => {
                let tt = tt.ok_or("no table for the re-search")?;
                let net = played.net.as_ref();
                let how = (named.unwrap_or(nodes), switches, named.is_some());
                researched(record, (tables, net), how, tt)
            }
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

/// Written under a temporary name and renamed into place, so that a values file is only ever whole.
///
/// # Errors
///
/// A chunk that cannot be read or does not replay, or a file that cannot be written.
pub fn write(chunk: &Path, dir: &Path, what: What, tt: Option<&Table>) -> Written {
    let shown = chunk.display();
    let bytes = fs::read(chunk).map_err(|e| format!("{shown}: {e}"))?;
    let out = encoded(&bytes, what, tt).map_err(|e| format!("{shown}: {e}"))?;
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

fn fill(
    next: &AtomicU64,
    done: &Mutex<Vec<Option<Written>>>,
    chunks: &[PathBuf],
    out: &Path,
    what: What,
) {
    // Only a re-search needs a table, and each thread must have one of its own.
    let searches = matches!(what, What::Researched(..));
    let table = searches.then(|| Table::new(HASH_MB)).flatten();
    loop {
        let i = usize::try_from(next.fetch_add(1, Ordering::Relaxed)).unwrap_or(usize::MAX);
        let Some(path) = chunks.get(i) else {
            return;
        };
        let written = write(path, out, what, table.as_ref());
        unpoisoned(done.lock())[i] = Some(written);
    }
}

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
            let work = move || fill(next, done, chunks, out, what);
            let spawned = search_thread().spawn_scoped(scope, work);
            handles.push(spawned.map_err(|e| format!("a thread: {e}"))?);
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

/// Refused if any file or directory named does not read, or if no table is found at all. The values
/// would otherwise be written with positions left unproven, or searched without the tables.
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

pub(super) fn from_args(args: &[String]) -> Result<(), Failure> {
    let (flags, paths) = split(args).map_err(Failure::Usage)?;
    let (mut out, mut what, mut threads, mut syzygy) = (None, None, 1, None);
    let mut net: Option<PathBuf> = None;
    let mut nodes: Option<u64> = None;
    for (name, value) in &flags {
        match name.as_str() {
            "--out" => out = Some(PathBuf::from(value)),
            "--net" => net = Some(PathBuf::from(value)),
            "--nodes" => {
                let count = number(name, value).ok().filter(|&n| n > 0);
                let refused = || Failure::Usage(NODE_COUNT.to_string());
                nodes = Some(count.ok_or_else(refused)?);
            }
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
        Some("proven" | "researched") => true,
        _ => return Err(Failure::Usage(WHAT.into())),
    };
    let researching = what == Some("researched");
    if net.is_some() && !researching {
        return Err(Failure::Usage(
            "--net FILE goes with --what researched and nothing else".to_string(),
        ));
    }
    if nodes.is_some() && !researching {
        return Err(Failure::Usage(
            "--nodes N goes with --what researched and nothing else".to_string(),
        ));
    }
    // A re-search at a named count is new at every position, so it may go without the tables.
    let missing = proving && nodes.is_none() && syzygy.is_none();
    if missing || (syzygy.is_some() && !proving) {
        return Err(Failure::Usage(
            "--syzygy DIR goes with --what proven or researched and nothing else".to_string(),
        ));
    }
    let Some(out) = out else {
        return Err(Failure::Usage("name --out DIR".to_string()));
    };
    if paths.is_empty() {
        return Err(Failure::Usage("name a chunk or a directory".to_string()));
    }
    let played = if researching {
        played_by(net.as_deref()).map_err(Failure::Work)?
    } else {
        Played::handcrafted()
    };
    let tables = syzygy.map(loaded).transpose().map_err(Failure::Usage)?;
    let (none, _) = Tables::load("", MAX_PROBE_LIMIT);
    let what = match (what, tables.as_ref()) {
        (Some("researched"), found) => What::Researched(found.unwrap_or(&none), &played, nodes),
        (_, Some(tables)) => What::Proven(tables),
        _ => What::Handcrafted,
    };
    let notes = write_all(&paths, &out, threads, what);
    report(notes.as_deref().unwrap_or_default(), tables.as_ref(), what);
    notes.map(|_| ()).map_err(Failure::Work)
}

/// Says what the files hold and what nobody checked, after the notes of the chunks themselves.
fn report(notes: &[String], tables: Option<&Tables>, what: What) {
    let mut stdout = io::stdout().lock();
    for note in notes {
        let _ = writeln!(stdout, "{note}");
    }
    if let Some(tables) = tables {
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
    if let What::Researched(_, played, named) = what {
        let _ = writeln!(stdout, "{}", researched_line(&hex(&played.sha256), named));
    }
    let _ = writeln!(
        stdout,
        "  not examined: each game's ending and its regeneration (datagen verify's)"
    );
}

fn researched_line(net: &str, named: Option<u64>) -> String {
    match named {
        Some(n) => format!(
            "re-searched every kept position with the net {net}, at {n} nodes and each chunk's \
             own switches"
        ),
        None => format!(
            "re-searched positions of {FEWEST} to {MOST} pieces with the net {net}, at each \
             chunk's own node count and switches"
        ),
    }
}

#[cfg(test)]
mod tests {
    use cadence_core::chess960::dfrc_fen;
    use cadence_core::position::Board;
    use cadence_core::{generate_legal, parse_uci};
    use cadence_dataset::chunk::{
        GameRecord, KIND_STANDARD, NO_SCORE, STANDARD_ARRAY, encode_move,
    };
    use cadence_dataset::values::{DECIDED_LOSS, DECIDED_WIN, UNPROVEN, UNSEARCHED};

    use super::{handcrafted, proven_by, stored, to_search};
    use crate::eval;
    use crate::score::{self, mate_in, mated_in, points, tb_loss_in, tb_win_in};
    use crate::syzygy::Wdl;

    /// Also returns the key and the evaluation of the position each move was played from.
    fn opening() -> (GameRecord, Vec<u64>, Vec<i16>) {
        let fen = dfrc_fen(u32::from(STANDARD_ARRAY), u32::from(STANDARD_ARRAY));
        let mut board = Board::from_fen(&fen).expect("the standard start");
        let (mut moves, mut keys, mut evaluations) = (Vec::new(), Vec::new(), Vec::new());
        for text in ["e2e4", "c7c5", "g1f3", "d7d6"] {
            let m = parse_uci(&generate_legal(&board), text).expect("legal");
            keys.push(board.key());
            evaluations
                .push(i16::try_from(score::value(eval::evaluate(&board))).expect("in range"));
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

    #[test]
    fn only_kept_positions_of_six_to_nine_pieces_are_searched_again() {
        assert!(to_search(20, 6, false, false, 35));
        assert!(to_search(20, 9, false, false, -120));
        for (ply, pieces, check, noisy, score) in [
            (20, 5, false, false, 35),
            (20, 10, false, false, 35),
            (3, 7, false, false, 35),
            (20, 7, true, false, 35),
            (20, 7, false, true, 35),
            (20, 7, false, false, NO_SCORE),
            (20, 7, false, false, 31_750),
        ] {
            assert!(
                !to_search(ply, pieces, check, noisy, score),
                "{ply} {pieces} {score}"
            );
        }
    }

    #[test]
    fn a_re_searched_score_is_stored_by_what_it_decides() {
        assert_eq!(stored(None), UNSEARCHED);
        assert_eq!(stored(Some(points(150))), 150);
        assert_eq!(stored(Some(points(-80))), -80);
        assert_eq!(stored(Some(tb_win_in(3))), DECIDED_WIN);
        assert_eq!(stored(Some(mate_in(5))), DECIDED_WIN);
        assert_eq!(stored(Some(tb_loss_in(3))), DECIDED_LOSS);
        assert_eq!(stored(Some(mated_in(4))), DECIDED_LOSS);
    }
}
