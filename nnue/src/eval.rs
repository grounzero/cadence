// SPDX-License-Identifier: GPL-3.0-or-later

//! The output layer: each lane is clamped to between 0 and 255 and squared, then multiplied by its
//! weight, and the total is scaled to centipawns as the side to move sees them.

use cadence_core::Colour;

use crate::accumulator::Accumulator;
use crate::net::{Network, OUTPUT_BLOCK, QA, QB, SCALE};

impl<const H: usize> Network<H> {
    /// `bucket` must be `output_bucket` of the pieces on the board. `evaluate_reference` works out
    /// the same value without the narrow arithmetic, and the tests hold the two equal.
    #[must_use]
    pub fn evaluate(&self, acc: &Accumulator<H>, stm: Colour, bucket: usize) -> i32 {
        let output = &self.output[bucket];
        let us = &acc.sums[stm.index()];
        let them = &acc.sums[stm.flip().index()];
        let sum = layer(us, &output[0].0) + layer(them, &output[1].0);
        let value = round_div(
            (sum / i64::from(QA) + i64::from(self.output_bias[bucket])) * i64::from(SCALE),
            i64::from(QA * QB),
        );
        i32::try_from(value).unwrap_or_else(|_| unreachable!("the load check bounds the sum"))
    }

    /// Works in `i64` throughout, so it cannot overflow, and `evaluate` must give the same value on
    /// every target.
    #[must_use]
    pub fn evaluate_reference(&self, acc: &Accumulator<H>, stm: Colour, bucket: usize) -> i32 {
        let output = &self.output[bucket];
        let mut sum = 0_i64;
        for (sums, weights) in [
            (&acc.sums[stm.index()], &output[0].0),
            (&acc.sums[stm.flip().index()], &output[1].0),
        ] {
            for (&s, &w) in sums.iter().zip(weights) {
                let c = i64::from(s).clamp(0, i64::from(QA));
                sum += c * c * i64::from(w);
            }
        }
        let value = round_div(
            (sum / i64::from(QA) + i64::from(self.output_bias[bucket])) * i64::from(SCALE),
            i64::from(QA * QB),
        );
        i32::try_from(value).unwrap_or_else(|_| unreachable!("the load check bounds the sum"))
    }
}

/// Rounds to the nearest whole number, with halves away from zero so that a score and its negation
/// round alike. `d` must be positive.
fn round_div(n: i64, d: i64) -> i64 {
    let half = d / 2;
    if n >= 0 {
        (n + half) / d
    } else {
        (n - half) / d
    }
}

/// A net wider than `OUTPUT_BLOCK` is added up a block at a time and the blocks in `i64`, because
/// its whole sum could leave `i32`.
fn layer<const H: usize>(sums: &[i16; H], weights: &[i16; H]) -> i64 {
    if H <= OUTPUT_BLOCK {
        return i64::from(block(sums, weights));
    }
    sums.chunks(OUTPUT_BLOCK)
        .zip(weights.chunks(OUTPUT_BLOCK))
        .map(|(s, w)| i64::from(block(s, w)))
        .sum()
}

/// The load check keeps a clamped lane times its weight inside `i16` and a block's sum inside
/// `i32`, which is what `output_dot` needs to be exact. For a full block that means weights
/// averaging no more than about 64 in size.
#[inline]
fn block(sums: &[i16], weights: &[i16]) -> i32 {
    let ceiling = i16::try_from(QA).unwrap_or(i16::MAX);
    cadence_unsafe::output_dot(sums, weights, ceiling)
}

#[cfg(test)]
mod tests {
    use super::round_div;

    #[test]
    fn the_final_division_rounds_halves_away_from_zero() {
        let d = 16_320;
        for (n, want) in [
            (0, 0),
            (8_159, 0),
            (8_160, 1),
            (-8_159, 0),
            (-8_160, -1),
            (3 * d + 8_159, 3),
            (3 * d + 8_160, 4),
            (-3 * d - 8_160, -4),
        ] {
            assert_eq!(round_div(n, d), want, "{n} / {d}");
            assert_eq!(round_div(-n, d), -want, "-{n} / {d}");
        }
    }
}
