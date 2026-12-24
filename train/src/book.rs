// SPDX-License-Identifier: GPL-3.0-or-later

//! Turns a tuning set into the trainer's records. Such a set is a text file with a FEN and White's
//! result in brackets on each line, and it carries no scores, so every record's score is 0.

use cadence_core::Colour;
use cadence_core::position::Board;
use cadence_core::random::Rng;
use cadence_dataset::trainer::{DRAW, LOSS, RECORD_LEN, WIN, encode};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Read {
    pub positions: u64,
    pub white_to_move: u64,
    /// The side to move's losses, draws and wins.
    pub results: [u64; 3],
}

/// Returns the board and White's result.
///
/// # Errors
///
/// Fails if the line has no bracketed result, has text after it, gives a result other than 1.0, 0.5
/// or 0.0, or has a FEN the board refuses.
pub fn parse_line(line: &str) -> Result<(Board, u8), String> {
    let open = line.rfind('[').ok_or("no bracketed result")?;
    let rest = &line[open + 1..];
    let close = rest.find(']').ok_or("no closing bracket")?;
    if !rest[close + 1..].trim().is_empty() {
        return Err("text after the result".to_string());
    }
    let white = match &rest[..close] {
        "1.0" => WIN,
        "0.5" => DRAW,
        "0.0" => LOSS,
        other => return Err(format!("result `{other}` is not 1.0, 0.5 or 0.0")),
    };
    let board = Board::from_fen(line[..open].trim()).map_err(|e| format!("FEN refused: {e:?}"))?;
    Ok((board, white))
}

/// Both lists are shuffled, because the trainer reads records in file order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Split {
    pub train: Vec<[u8; RECORD_LEN]>,
    pub holdout: Vec<[u8; RECORD_LEN]>,
}

/// Holds out the first position and every `every`-th one after it, and gives the rest to training.
/// Blank lines are skipped and not counted as positions.
///
/// # Errors
///
/// Fails if `every` is below 2 or `parse_line` refuses a line, and gives that line's number.
pub fn convert(text: &str, seed: u64, every: usize) -> Result<(Split, Read), String> {
    if every < 2 {
        return Err(format!(
            "holding out every {every}th line leaves nothing to train on"
        ));
    }
    let mut split = Split {
        train: Vec::new(),
        holdout: Vec::new(),
    };
    let mut read = Read::default();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let (board, white) = parse_line(line).map_err(|e| format!("line {}: {e}", i + 1))?;
        let to_move = board.side_to_move();
        let result = if to_move == Colour::White {
            white
        } else {
            WIN - white
        };
        let record = encode(&board, 0, result);
        if read.positions % every as u64 == 0 {
            split.holdout.push(record);
        } else {
            split.train.push(record);
        }
        read.positions += 1;
        read.white_to_move += u64::from(to_move == Colour::White);
        read.results[usize::from(result)] += 1;
    }
    let mut rng = Rng::new(seed);
    for records in [&mut split.train, &mut split.holdout] {
        for i in (1..records.len()).rev() {
            records.swap(i, rng.below(i + 1));
        }
    }
    Ok((split, read))
}
