// SPDX-License-Identifier: GPL-3.0-or-later

//! The `lines` subcommand: prints each game of a chunk as a line that `walk` reads, so that a
//! program outside this one can score the same positions.

use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use cadence_core::{FenStyle, generate_legal};
use cadence_dataset::chunk::{Chunk, GameRecord, decode_move};

use super::Failure;
use super::verify::chunk_paths;

/// The line is the board that the first stored move is played from, then `moves` and every stored
/// move, so a values file's list for the game is as long as the line's moves. Castling is written
/// as the king taking its rook, and each castling right by its rook's file.
///
/// # Errors
///
/// A start, a random ply or a move the rules do not allow.
pub fn line(record: &GameRecord) -> Result<String, String> {
    let mut board = record.start()?;
    let mut text = board.to_fen(FenStyle::Shredder);
    text.push_str(" moves");
    for &(bits, _) in &record.moves {
        let m = decode_move(&generate_legal(&board), bits)
            .ok_or_else(|| format!("move {bits:#06x} is not legal"))?;
        text.push(' ');
        text.push_str(&m.to_uci_chess960());
        board.play(m);
    }
    Ok(text)
}

/// A line starting with `#` names the chunk before its games, which `walk` skips.
fn print(path: &Path, out: &mut impl Write) -> Result<(), String> {
    let name = path.display();
    let bytes = fs::read(path).map_err(|e| format!("{name}: {e}"))?;
    let chunk = Chunk::read(&bytes).map_err(|e| format!("{name}: {e}"))?;
    writeln!(out, "# {name}").map_err(|e| format!("stdout: {e}"))?;
    for record in &chunk.records {
        let game = line(record).map_err(|e| format!("{name}, game {}: {e}", record.index))?;
        writeln!(out, "{game}").map_err(|e| format!("stdout: {e}"))?;
    }
    Ok(())
}

pub(super) fn from_args(args: &[String]) -> Result<(), Failure> {
    if args.is_empty() {
        return Err(Failure::Usage("lines needs a chunk".to_string()));
    }
    if let Some(option) = args.iter().find(|a| a.starts_with("--")) {
        let refused = format!("{option} is not a lines option");
        return Err(Failure::Usage(refused));
    }
    let mut out = BufWriter::new(io::stdout().lock());
    for path in args {
        for chunk in chunk_paths(Path::new(path)).map_err(Failure::Work)? {
            print(&chunk, &mut out).map_err(Failure::Work)?;
        }
    }
    out.flush()
        .map_err(|e| Failure::Work(format!("stdout: {e}")))
}

#[cfg(test)]
mod tests {
    use cadence_core::{FenStyle, generate_legal, parse_uci};
    use cadence_dataset::chunk::{GameRecord, KIND_STANDARD, STANDARD_ARRAY, encode_move};

    use super::line;

    #[test]
    fn a_line_is_the_first_position_and_the_stored_moves() {
        let mut record = GameRecord {
            index: 0,
            seed: 1,
            kind: KIND_STANDARD,
            white: STANDARD_ARRAY,
            black: STANDARD_ARRAY,
            plies: Vec::new(),
            moves: Vec::new(),
            outcome: 2,
            ending: 2,
            refused: 0,
        };
        let mut board = record.start().expect("the standard start");
        let start = board.to_fen(FenStyle::Shredder);
        for text in ["e2e4", "e7e5", "g1f3"] {
            let m = parse_uci(&generate_legal(&board), text).expect("a legal move");
            record.moves.push((encode_move(m), 0));
            board.play(m);
        }
        let expected = format!("{start} moves e2e4 e7e5 g1f3");
        assert_eq!(line(&record), Ok(expected));
        record.moves[1].0 = record.moves[0].0;
        assert!(line(&record).is_err());
    }
}
