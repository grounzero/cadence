// SPDX-License-Identifier: GPL-3.0-or-later

//! A test of the recipe itself: trained on a small set whose targets are consistent, it must
//! memorise them. Beside that, it reads how far the loss on real data falls below that of a
//! constant guess.

use std::collections::BTreeSet;
use std::io::Read as _;
use std::path::Path;

use cadence_core::chess960::dfrc_fen;
use cadence_core::generate_legal;
use cadence_core::position::Board;
use cadence_core::random::Rng;
use cadence_dataset::trainer::{RECORD_LEN, encode};

use crate::validate::{Example, example, sigmoid, target};

/// Each position is a different network input with one target.
pub const SYNTHETIC_POSITIONS: usize = 64;

/// The furthest a memorised position's output may be from its target, as a probability.
pub const MEMORISED: f64 = 0.02;

/// The outputs must be further than this, on average, from the targets with the two shares swapped.
/// That shows the trainer means the same by the result share as the recipe does.
pub const BLEND_GAP: f64 = 0.1;

/// The constant guess is worked out from this many records at the start of the data.
pub const REAL_SAMPLE: usize = 100_000;

/// The bytes of a record that hold the pieces. The side to move is always stored as White, so these
/// are the network's whole input.
const INPUT: usize = 24;

/// `worst` is the largest distance from a target. `swapped` is the mean distance from the targets
/// with the two shares swapped.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SyntheticReading {
    pub worst: f64,
    pub swapped: f64,
}

/// Scores and results are drawn independently, so that swapping the two shares gives different
/// targets.
///
/// # Panics
///
/// Never, because the start position always parses.
#[must_use]
pub fn synthetic(seed: u64) -> Vec<[u8; RECORD_LEN]> {
    let mut rng = Rng::new(seed);
    let mut inputs = BTreeSet::new();
    let mut out = Vec::new();
    while out.len() < SYNTHETIC_POSITIONS {
        let mut board = Board::from_fen(&dfrc_fen(518, 518)).expect("the standard start parses");
        for _ in 0..4 + rng.below(40) {
            let legal = generate_legal(&board);
            let Some(&m) = legal.as_slice().get(rng.below(legal.len().max(1))) else {
                break;
            };
            board.play(m);
        }
        let score = i16::try_from(rng.below(1_601)).unwrap_or(800) - 800;
        let result = u8::try_from(rng.below(3)).unwrap_or(1);
        let record = encode(&board, score, result);
        if inputs.insert(record[..INPUT].to_vec()) {
            out.push(record);
        }
    }
    out
}

fn mean(sum: f64, n: usize) -> f64 {
    u32::try_from(n)
        .ok()
        .filter(|&n| n > 0)
        .map_or(f64::NAN, |n| sum / f64::from(n))
}

/// `outputs` must be in the order of `examples`.
///
/// # Errors
///
/// Fails if an output is further than `MEMORISED` from its target, or the outputs are within
/// `BLEND_GAP` of the swapped targets on average.
pub fn synthetic_bar(
    outputs: &[f32],
    examples: &[Example],
    result_share: f32,
    scale: f32,
) -> Result<SyntheticReading, String> {
    if outputs.len() != examples.len() || examples.is_empty() {
        return Err(format!(
            "{} outputs for {} examples",
            outputs.len(),
            examples.len()
        ));
    }
    let (mut worst, mut swapped) = (0.0_f64, 0.0);
    for (&output, example) in outputs.iter().zip(examples) {
        let p = sigmoid(f64::from(output));
        worst = worst.max((p - target(example, result_share, scale)).abs());
        swapped += (p - target(example, 1.0 - result_share, scale)).abs();
    }
    let reading = SyntheticReading {
        worst,
        swapped: mean(swapped, examples.len()),
    };
    if reading.worst > MEMORISED || reading.swapped.is_nan() || reading.swapped <= BLEND_GAP {
        return Err(format!(
            "the synthetic set was not memorised at the stated result share: {:.4} at worst from \
             its target, bar {MEMORISED}, and {:.4} on average from the swapped reading, bar above \
             {BLEND_GAP}",
            reading.worst, reading.swapped
        ));
    }
    Ok(reading)
}

/// The best constant guess is the mean of the targets, so its loss is their variance.
#[must_use]
pub fn constant_loss(examples: &[Example], result_share: f32, scale: f32) -> f64 {
    let targets: Vec<f64> = examples
        .iter()
        .map(|e| target(e, result_share, scale))
        .collect();
    let centre = mean(targets.iter().sum(), targets.len());
    let squares = targets.iter().map(|t| (t - centre) * (t - centre)).sum();
    mean(squares, targets.len())
}

/// The ratio is only reported, because no figure has been set for what a good net should reach.
#[must_use]
pub fn real_reading(trained: f64, constant: f64) -> String {
    format!(
        "real data trained to {trained:.6}, the best constant guess {constant:.6}, ratio {:.3}; a \
         reading, not a bar, until the canary's data measures one",
        trained / constant
    )
}

/// Reads across the files in the order given.
///
/// # Errors
///
/// Fails if a file cannot be read or a record does not decode.
pub fn first_records(data: &[&Path], n: usize) -> Result<Vec<Example>, String> {
    let mut out = Vec::new();
    for path in data {
        let want = (n - out.len()) * RECORD_LEN;
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(want as u64).read_to_end(&mut bytes))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        for record in bytes.as_chunks::<RECORD_LEN>().0 {
            out.push(example(record).map_err(|e| format!("{}: {e}", path.display()))?);
        }
        if out.len() >= n {
            break;
        }
    }
    Ok(out)
}
