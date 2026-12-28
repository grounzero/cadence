// SPDX-License-Identifier: GPL-3.0-or-later

//! Reads holdout records back as positions, and scores the trainer's output for each against the
//! target that its run trained on.

use cadence_core::position::Board;
use cadence_dataset::trainer::RECORD_LEN;
use cadence_nnue::{
    AccumulatorStack, HIDDEN, Layout, LoadError, Network, Provenance, WIDE, WIDER, output_bucket,
};

use crate::export::width_within;

/// Stands in for the trainer's commit, which a checkpoint does not name yet.
const UNNAMED: &str = "0000000000000000000000000000000000000000";

/// The side to move is always White here, because that is how a record stores a position. The score
/// and the result are that side's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Example {
    pub fen: String,
    pub score: i16,
    /// 0 loss, 1 draw, 2 win.
    pub result: u8,
}

/// In the order a record numbers the piece types.
const LETTERS: [char; 6] = ['P', 'N', 'B', 'R', 'Q', 'K'];

/// A record is the occupied squares, four bits for each piece in square order, the score and the
/// result. Bit 3 of a piece marks it as the other side's.
///
/// # Errors
///
/// Fails on bits that name no piece, more than 32 pieces or a result above 2.
pub fn example(record: &[u8; RECORD_LEN]) -> Result<Example, String> {
    let mut occupancy = [0; 8];
    occupancy.copy_from_slice(&record[..8]);
    let occupancy = u64::from_le_bytes(occupancy);
    if occupancy.count_ones() > 32 {
        return Err(format!("{} pieces", occupancy.count_ones()));
    }
    let mut squares = [None; 64];
    let mut n = 0;
    for (sq, cell) in squares.iter_mut().enumerate() {
        if occupancy >> sq & 1 == 1 {
            let nibble = record[8 + n / 2] >> (4 * (n % 2)) & 0xf;
            let letter = *LETTERS
                .get(usize::from(nibble & 7))
                .ok_or_else(|| format!("piece nibble {nibble}"))?;
            *cell = Some(if nibble & 8 == 0 {
                letter
            } else {
                letter.to_ascii_lowercase()
            });
            n += 1;
        }
    }
    let mut placement = String::new();
    for rank in (0..8).rev() {
        let mut empty = 0;
        for file in 0..8 {
            match squares[8 * rank + file] {
                Some(letter) => {
                    if empty > 0 {
                        placement.push_str(&empty.to_string());
                        empty = 0;
                    }
                    placement.push(letter);
                }
                None => empty += 1,
            }
        }
        if empty > 0 {
            placement.push_str(&empty.to_string());
        }
        if rank > 0 {
            placement.push('/');
        }
    }
    let result = record[26];
    if result > 2 {
        return Err(format!("result {result}"));
    }
    Ok(Example {
        fen: format!("{placement} w - - 0 1"),
        score: i16::from_le_bytes([record[24], record[25]]),
        result,
    })
}

#[must_use]
pub fn sigmoid(x: f64) -> f64 {
    1.0 / (1.0 + (-x).exp())
}

/// Must blend the result and the score exactly as the trainer does, or a validation loss could not
/// be compared with a training loss.
#[must_use]
pub fn target(example: &Example, result_share: f32, scale: f32) -> f64 {
    let share = f64::from(result_share);
    share * f64::from(example.result) / 2.0
        + (1.0 - share) * sigmoid(f64::from(example.score) / f64::from(scale))
}

/// A share other than the run's is for comparing nets that were trained with different shares.
///
/// # Errors
///
/// Fails if the given share is outside 0 to 1.
pub fn score_share(run: f32, given: Option<f32>) -> Result<f32, String> {
    match given {
        Some(share) if !(0.0..=1.0).contains(&share) => {
            Err(format!("--score-share {share} is outside [0, 1]"))
        }
        Some(share) => Ok(share),
        None => Ok(run),
    }
}

#[must_use]
pub fn score_note(scored: f32, run: f32) -> String {
    if scored.to_bits() == run.to_bits() {
        format!("scored at result share {scored}, the run's")
    } else {
        format!("scored at result share {scored}, not the run's {run}")
    }
}

/// Must be the recipe's own loss, the squared gap between the sigmoid of the output and the target.
#[must_use]
pub fn loss(output: f32, example: &Example, result_share: f32, scale: f32) -> f64 {
    let difference = sigmoid(f64::from(output)) - target(example, result_share, scale);
    difference * difference
}

/// How far the quantised loss may be from the trainer's, as a share of the trainer's. Rounding
/// moves it far less than this, and a misread export far more.
pub const QUANTISED_MARGIN: f64 = 0.02;

/// Added to the margin, because a loss near zero would otherwise be held to its own rounding error.
pub const QUANTISED_FLOOR: f64 = 1e-6;

/// Scores the quantised weights with the engine's own integer evaluation, and compares that loss
/// with `trainer`, the trainer's own over the same examples.
///
/// # Errors
///
/// Fails if the engine's loader refuses the weights, a position does not parse or the loss is
/// outside the margin.
pub fn quantised_check(
    quantised: &[u8],
    layout: impl Into<Layout>,
    examples: &[Example],
    result_share: f32,
    scale: f32,
    trainer: f64,
) -> Result<f64, String> {
    let layout = layout.into();
    let sum = match width_within(quantised.len(), layout) {
        Some(WIDER) => loaded_sum::<WIDER>(quantised, layout, examples, result_share, scale)?,
        Some(WIDE) => loaded_sum::<WIDE>(quantised, layout, examples, result_share, scale)?,
        _ => loaded_sum::<HIDDEN>(quantised, layout, examples, result_share, scale)?,
    };
    let n = u32::try_from(examples.len())
        .ok()
        .filter(|&n| n > 0)
        .ok_or("no example to score")?;
    let loss = sum / f64::from(n);
    if (loss - trainer).abs() > QUANTISED_MARGIN * trainer + QUANTISED_FLOOR {
        return Err(format!(
            "the quantised loss {loss:.6} is outside {QUANTISED_MARGIN} of the trainer's \
             {trainer:.6}, so the export may be misread"
        ));
    }
    Ok(loss)
}

fn loaded_sum<const H: usize>(
    quantised: &[u8],
    layout: Layout,
    examples: &[Example],
    result_share: f32,
    scale: f32,
) -> Result<f64, String> {
    let payload = quantised
        .get(..layout.payload_len(H))
        .ok_or("shorter than a net's weights")?;
    let unnamed = Provenance::External("checkpoint".to_string());
    let net = Network::<H>::load_payload_shaped(payload, layout, unnamed, UNNAMED, [0; 32])
        .map_err(|e: LoadError| format!("the engine's loader refuses it: {e}"))?;
    quantised_sum(&net, examples, result_share, scale)
}

fn quantised_sum<const H: usize>(
    net: &Network<H>,
    examples: &[Example],
    result_share: f32,
    scale: f32,
) -> Result<f64, String> {
    let mut sum = 0.0;
    for example in examples {
        let board = Board::from_fen(&example.fen).map_err(|e| format!("{}: {e:?}", example.fen))?;
        let stack = AccumulatorStack::new(net, &board);
        let bucket = output_bucket(board.occupied().count());
        let cp = net.evaluate(stack.current(), board.side_to_move(), bucket);
        let output = (f64::from(cp) / f64::from(scale)) as f32;
        sum += loss(output, example, result_share, scale);
    }
    Ok(sum)
}

/// The trainer's log has one `superbatch,batch,loss` line for each batch it reports, and the result
/// is the mean over `superbatch`.
#[must_use]
pub fn training_loss(log: &str, superbatch: usize) -> Option<f64> {
    let losses: Vec<f64> = log
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(',');
            let sb: usize = fields.next()?.trim().parse().ok()?;
            let _batch = fields.next()?;
            let loss: f64 = fields.next()?.trim().parse().ok()?;
            (sb == superbatch).then_some(loss)
        })
        .collect();
    let n = u32::try_from(losses.len()).ok().filter(|&n| n > 0)?;
    Some(losses.iter().sum::<f64>() / f64::from(n))
}
