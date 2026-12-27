// SPDX-License-Identifier: GPL-3.0-or-later

//! Checks a chunk against its checksum file, this build's settings and the rules of chess, playing
//! every game through to the ending it names. With `--replay`, a sample is also searched again and
//! must come out byte for byte the same.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use cadence_core::{Colour, PieceType, generate_legal};
use cadence_dataset::chunk::{Chunk, GameRecord, Header, chunk_name, decode_move};
use cadence_dataset::constants::{RANDOM_MOVES, SCREEN_NODES, WINDOW};
use cadence_dataset::filter::longest_won_run;
use cadence_dataset::sha256::{hex, sha256};

use super::game::{Ending, Outcome, Switches, ending};
use super::packed::{self, chunk_seed};
use super::{HASH_MB, NODES, Played, game_seed};
use crate::eval::{self, PHASE_MAX};
use crate::position::Position;
use crate::transposition_table::Table;

/// In pawns. The first and the last count also hold every larger lead.
pub const BALANCE_CAP: i32 = 9;

/// A won run is at least this many labels in a row, among a game's last `RUN_WINDOW`, that each
/// show one side ahead by `RUN_WIN_CP` or more, which is how the converter's adjudication tests a
/// ply.
pub const RUN_LABELS: usize = 8;

pub const RUN_WIN_CP: i16 = 1_000;

/// In a fifty-move draw the last 100 labels are everything since the last capture or pawn move.
pub const RUN_WINDOW: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub name: String,
    pub sha256: String,
    pub header: Header,
    pub games: u64,
    pub plies: u64,
    pub kinds: [u64; 2],
    /// By start kind, then by the number `Ending::code` gives.
    pub endings: [[u64; 5]; 2],
    /// By start kind, then by the number `Outcome::code` gives.
    pub outcomes: [[u64; 3]; 2],
    /// Positions counted by game phase, and in `balance` by White's lead in pawns. The random moves
    /// at the start of a game are not counted.
    pub phase: Vec<u64>,
    pub balance: Vec<u64>,
    /// Games searched again and compared, where every game is at least played through.
    pub replayed: u64,
    /// By the number `Ending::code` gives, games with a won run as `RUN_LABELS` defines it.
    pub won_runs: [u64; 5],
}

/// `replay_every` searches again each game whose index it divides, so game 0 is always one of them.
/// A chunk whose header names a net needs that same net in `played`.
///
/// # Errors
///
/// The first check that fails, naming the chunk and, for a game, its index.
pub fn chunk(
    path: &Path,
    replay_every: Option<u32>,
    tt: &Table,
    played: &Played,
) -> Result<Summary, String> {
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let at = |e: String| format!("{name}: {e}");
    let bytes = fs::read(path).map_err(|e| at(e.to_string()))?;
    let digest = hex(&sha256(&bytes));
    sidecar(path, &name, &digest).map_err(at)?;
    let read = Chunk::read(&bytes).map_err(at)?;
    built_here(&read.header, played.sha256).map_err(at)?;
    let player = if read.header.net_sha256 == [0; 32] {
        None
    } else {
        let net = played.net.as_ref();
        Some(net.ok_or_else(|| at("the header names a network and none was loaded".to_string()))?)
    };
    let expected = chunk_name(read.header.run_seed, read.header.chunk_index);
    if name != expected {
        return Err(at(format!("its header names it {expected}")));
    }
    let seed = chunk_seed(read.header.run_seed, read.header.chunk_index);
    let mut summary = Summary {
        name: name.clone(),
        sha256: digest,
        header: read.header.clone(),
        games: 0,
        plies: 0,
        kinds: [0; 2],
        endings: [[0; 5]; 2],
        outcomes: [[0; 3]; 2],
        phase: vec![0; PHASE_MAX as usize + 1],
        balance: vec![0; 2 * BALANCE_CAP as usize + 1],
        replayed: 0,
        won_runs: [0; 5],
    };
    for record in &read.records {
        let game = |e: String| at(format!("game {}: {e}", record.index));
        let want = game_seed(seed, u64::from(record.index));
        if record.seed != want {
            return Err(game(format!(
                "seed {:016x}, where its chunk and index give {want:016x}",
                record.seed
            )));
        }
        replay(record, &mut summary).map_err(game)?;
        if replay_every.is_some_and(|n| n > 0 && record.index.is_multiple_of(n)) {
            let header = &read.header;
            let switches = Switches {
                stand_pat_fail_soft: header.stand_pat_fail_soft != 0,
                table_margins: header.table_margins != 0,
            };
            let again = packed::play(
                seed,
                record.index,
                header.standard_share,
                switches,
                tt,
                player,
            );
            let (stored, regenerated) = (
                record.encode().map_err(game)?,
                again.encode().map_err(game)?,
            );
            if stored != regenerated {
                return Err(game("does not regenerate as written".to_string()));
            }
            summary.replayed += 1;
        }
    }
    Ok(summary)
}

/// The line must be exactly what `shasum -a 256` writes, so that the tool can check the chunk too.
fn sidecar(path: &Path, name: &str, digest: &str) -> Result<(), String> {
    let side = PathBuf::from(format!("{}.sha256", path.display()));
    let text = fs::read_to_string(&side).map_err(|_| format!("{name}.sha256 is missing"))?;
    let want = format!("{digest}  {name}\n");
    if text != want {
        let said = text.split_whitespace().next().unwrap_or("");
        return Err(format!("SHA-256 {digest}, and its sidecar says {said}"));
    }
    Ok(())
}

/// Only a build with the settings and the net that shaped a chunk's games can play them again, so
/// any other chunk is refused. So is one built from a modified tree or from no known commit.
pub(super) fn built_here(header: &Header, net: [u8; 32]) -> Result<(), String> {
    let built: [(&str, i64, i64); 5] = [
        (
            "nodes",
            header.nodes.into(),
            i64::try_from(NODES).unwrap_or(i64::MAX),
        ),
        (
            "screen nodes",
            header.screen_nodes.into(),
            i64::try_from(SCREEN_NODES).unwrap_or(i64::MAX),
        ),
        (
            "hash",
            header.hash_mb.into(),
            i64::try_from(HASH_MB).unwrap_or(i64::MAX),
        ),
        (
            "random plies",
            header.random_plies.into(),
            i64::try_from(RANDOM_MOVES).unwrap_or(i64::MAX),
        ),
        ("window", header.window.into(), WINDOW.into()),
    ];
    for (field, named, here) in built {
        if named != here {
            return Err(format!(
                "the header names {field} {named} and this build's is {here}"
            ));
        }
    }
    if header.standard_share > 100 {
        return Err(format!(
            "the header names a standard share of {}",
            header.standard_share
        ));
    }
    if header.net_sha256 != [0; 32] && header.net_sha256 != net {
        let loaded = if net == [0; 32] {
            "none".to_string()
        } else {
            hex(&net)
        };
        return Err(format!(
            "the header names network {} and the one loaded is {loaded}",
            hex(&header.net_sha256)
        ));
    }
    if header.commit == [0; 20] {
        return Err("the header names no commit".to_string());
    }
    if header.modified != 0 {
        return Err("the header says a modified tree built it".to_string());
    }
    Ok(())
}

fn replay(record: &GameRecord, summary: &mut Summary) -> Result<(), String> {
    let mut board = Position::new(record.start()?);
    let white_first = board.side_to_move() == Colour::White;
    for &(bits, _) in &record.moves {
        if let Some((end, _)) = ending(&board) {
            return Err(format!("a move after the game ended by {}", end.word()));
        }
        let pawns = balance(&board).clamp(-BALANCE_CAP, BALANCE_CAP) + BALANCE_CAP;
        summary.phase[eval::phase(&board) as usize] += 1;
        summary.balance[pawns as usize] += 1;
        let m = decode_move(&generate_legal(&board), bits)
            .ok_or_else(|| format!("move {bits:#06x} is not legal"))?;
        board.play(m);
    }
    let found = ending(&board).ok_or("the moves do not end the game")?;
    let stored = (
        stored_ending(record.ending)?,
        stored_outcome(record.outcome)?,
    );
    if found != stored {
        return Err(format!(
            "the moves end {} {} and the record says {} {}",
            found.1.text(),
            found.0.word(),
            stored.1.text(),
            stored.0.word()
        ));
    }
    let kind = usize::from(record.kind);
    summary.games += 1;
    summary.plies += record.moves.len() as u64;
    summary.kinds[kind] += 1;
    let end = usize::from(record.ending);
    summary.endings[kind][end] += 1;
    summary.outcomes[kind][usize::from(record.outcome)] += 1;
    if longest_won_run(&record.moves, white_first, RUN_WIN_CP, RUN_WINDOW) >= RUN_LABELS {
        summary.won_runs[end] += 1;
    }
    Ok(())
}

fn stored_ending(code: u8) -> Result<Ending, String> {
    Ending::from_code(code).ok_or_else(|| format!("ending {code}"))
}

fn stored_outcome(code: u8) -> Result<Outcome, String> {
    Outcome::from_code(code).ok_or_else(|| format!("outcome {code}"))
}

fn balance(board: &cadence_core::position::Board) -> i32 {
    let values = [
        (PieceType::Pawn, 1),
        (PieceType::Knight, 3),
        (PieceType::Bishop, 3),
        (PieceType::Rook, 5),
        (PieceType::Queen, 9),
    ];
    let white = board.by_colour(cadence_core::Colour::White);
    values
        .iter()
        .map(|&(pt, v)| {
            let all = board.by_type(pt);
            let ours = (all & white).count();
            let theirs = all.count() - ours;
            v * (i32::try_from(ours).unwrap_or(0) - i32::try_from(theirs).unwrap_or(0))
        })
        .sum()
}

/// A directory's chunks are sorted by name, because the order it lists them in is not fixed.
///
/// # Errors
///
/// A path that cannot be read.
pub fn chunk_paths(path: &Path) -> Result<Vec<PathBuf>, String> {
    if !path.is_dir() {
        return Ok(vec![path.to_path_buf()]);
    }
    let mut paths = Vec::new();
    for entry in fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))? {
        let entry = entry.map_err(|e| e.to_string())?.path();
        if entry.extension().is_some_and(|e| e == "cdg") {
            paths.push(entry);
        }
    }
    paths.sort();
    Ok(paths)
}

/// The settings every chunk shares, then a row for each chunk.
///
/// # Errors
///
/// Chunks that disagree about their commit, version, build or settings, which are not one dataset.
pub fn manifest(summaries: &[Summary]) -> Result<String, String> {
    let first = summaries.first().ok_or("no chunk to list")?;
    let settings = |h: &Header| {
        (
            h.commit,
            h.version.clone(),
            h.target.clone(),
            h.features.clone(),
            h.cfg_sha256,
            h.nodes,
            h.screen_nodes,
            h.hash_mb,
            h.random_plies,
            h.window,
            h.standard_share,
            // Grouped, because the standard library compares tuples of at most twelve.
            (h.games_planned, h.stand_pat_fail_soft, h.table_margins),
        )
    };
    if let Some(other) = summaries
        .iter()
        .find(|s| settings(&s.header) != settings(&first.header))
    {
        return Err(format!(
            "{} and {} were written by different builds or settings",
            first.name, other.name
        ));
    }
    let h = &first.header;
    let mut seeds: Vec<String> = summaries
        .iter()
        .map(|s| format!("{:016x}", s.header.run_seed))
        .collect();
    seeds.dedup();
    let mut text = String::new();
    let _ = writeln!(
        text,
        "# cadence dataset manifest, written by datagen verify --manifest"
    );
    let _ = writeln!(text, "commit\t{}", hex(&h.commit));
    let _ = writeln!(text, "version\t{}", h.version);
    let _ = writeln!(
        text,
        "nodes\t{}\nscreen-nodes\t{}\nhash\t{}",
        h.nodes, h.screen_nodes, h.hash_mb
    );
    let _ = writeln!(
        text,
        "random-plies\t{}\nwindow\t{}\nstandard-share\t{}",
        h.random_plies, h.window, h.standard_share
    );
    // A line is written only where the switch is on, so that a dataset made with both off has the
    // same manifest as one made by a build without the switches.
    if h.stand_pat_fail_soft != 0 {
        let _ = writeln!(text, "stand-pat\tfail-soft");
    }
    if h.table_margins != 0 {
        let _ = writeln!(text, "margins\ttable");
    }
    let _ = writeln!(text, "chunk-games\t{}", h.games_planned);
    let _ = writeln!(text, "run-seeds\t{}", seeds.join(" "));
    let _ = writeln!(text, "chunk\tsha256\tgames\tplies\tuniform\tstandard");
    for s in summaries {
        let _ = writeln!(
            text,
            "{}\t{}\t{}\t{}\t{}\t{}",
            s.name, s.sha256, s.games, s.plies, s.kinds[0], s.kinds[1]
        );
    }
    Ok(text)
}

#[must_use]
#[expect(
    clippy::cast_precision_loss,
    reason = "a position count is far below 2^52"
)]
pub fn report(summaries: &[Summary]) -> String {
    let mut text = String::new();
    let (mut kinds, mut endings, mut outcomes) = ([0_u64; 2], [[0_u64; 5]; 2], [[0_u64; 3]; 2]);
    let mut phase = vec![0_u64; PHASE_MAX as usize + 1];
    let mut lead = vec![0_u64; 2 * BALANCE_CAP as usize + 1];
    let (mut games, mut plies, mut replayed) = (0, 0, 0);
    let mut won_runs = [0_u64; 5];
    for s in summaries {
        games += s.games;
        plies += s.plies;
        replayed += s.replayed;
        for k in 0..2 {
            kinds[k] += s.kinds[k];
            for (all, n) in endings[k].iter_mut().zip(s.endings[k]) {
                *all += n;
            }
            for (all, n) in outcomes[k].iter_mut().zip(s.outcomes[k]) {
                *all += n;
            }
        }
        for (all, n) in phase.iter_mut().zip(&s.phase) {
            *all += n;
        }
        for (all, n) in lead.iter_mut().zip(&s.balance) {
            *all += n;
        }
        for (all, n) in won_runs.iter_mut().zip(s.won_runs) {
            *all += n;
        }
    }
    let _ = writeln!(
        text,
        "chunks {} games {games} plies {plies} replayed {replayed}",
        summaries.len()
    );
    for (k, kind) in ["uniform", "standard"].iter().enumerate() {
        let (e, o) = (endings[k], outcomes[k]);
        let _ = writeln!(
            text,
            "{kind} games {} endings mate {} stalemate {} repetition {} fifty {} material {} \
             outcomes white {} black {} draw {}",
            kinds[k], e[0], e[1], e[2], e[3], e[4], o[0], o[1], o[2]
        );
    }
    let w = won_runs;
    let _ = writeln!(
        text,
        "won runs of {RUN_LABELS} labels at {RUN_WIN_CP} cp in the last {RUN_WINDOW}, by ending: \
         mate {} stalemate {} repetition {} fifty {} material {}",
        w[0], w[1], w[2], w[3], w[4]
    );
    let positions: u64 = phase.iter().sum();
    let share = |n: u64| 100.0 * n as f64 / positions.max(1) as f64;
    let _ = writeln!(
        text,
        "phase (0 bare, {PHASE_MAX} full), every position of the game proper"
    );
    for (p, &n) in phase.iter().enumerate() {
        let _ = writeln!(text, "  {p:>3} {n:>10} {:>6.2}%", share(n));
    }
    let _ = writeln!(text, "balance (White's lead in pawns)");
    for (i, &n) in lead.iter().enumerate() {
        let pawns = i32::try_from(i).unwrap_or(i32::MAX) - BALANCE_CAP;
        let _ = writeln!(text, "  {pawns:>+3} {n:>10} {:>6.2}%", share(n));
    }
    text
}
