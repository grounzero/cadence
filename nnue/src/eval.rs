// SPDX-License-Identifier: GPL-3.0-or-later

//! The output layer: each activation clamped to [0, 255] and squared, weighted, summed and
//! scaled to centipawns from the side to move's view.

use cadence_core::Colour;

use crate::accumulator::Accumulator;
use crate::net::{Network, QA, QB, SCALE};

impl<const H: usize> Network<H> {
    /// The fast form, multiplying the clamped activation by its weight in `i16` and widening only
    /// the second product, which the load check keeps exact; the two perspectives add in `i64`.
    #[must_use]
    pub fn evaluate(&self, acc: &Accumulator<H>, stm: Colour) -> i32 {
        let us = &acc.sums[stm.index()];
        let them = &acc.sums[stm.flip().index()];
        let sum = layer(us, &self.output[0]) + layer(them, &self.output[1]);
        let value = round_div(
            (sum / i64::from(QA) + i64::from(self.output_bias)) * i64::from(SCALE),
            i64::from(QA * QB),
        );
        i32::try_from(value).unwrap_or_else(|_| unreachable!("the load check bounds the sum"))
    }

    /// The same value by the plainest arithmetic, in `i64` throughout: the oracle the fast form
    /// and every target's build must equal.
    #[must_use]
    pub fn evaluate_reference(&self, acc: &Accumulator<H>, stm: Colour) -> i32 {
        let mut sum = 0_i64;
        for (sums, weights) in [
            (&acc.sums[stm.index()], &self.output[0]),
            (&acc.sums[stm.flip().index()], &self.output[1]),
        ] {
            for (&s, &w) in sums.iter().zip(weights) {
                let c = i64::from(s).clamp(0, i64::from(QA));
                sum += c * c * i64::from(w);
            }
        }
        let value = round_div(
            (sum / i64::from(QA) + i64::from(self.output_bias)) * i64::from(SCALE),
            i64::from(QA * QB),
        );
        i32::try_from(value).unwrap_or_else(|_| unreachable!("the load check bounds the sum"))
    }
}

/// To the nearest whole, halves away from zero, so a score and its negation round alike; `d` is
/// positive.
fn round_div(n: i64, d: i64) -> i64 {
    let half = d / 2;
    if n >= 0 {
        (n + half) / d
    } else {
        (n - half) / d
    }
}

/// Lanes summed at a time, a count every width is a whole number of.
const TILE: usize = 256;

/// One perspective's weighted sum, a tile at a time, the tiles adding in `i64`.
fn layer<const H: usize>(sums: &[i16; H], weights: &[i16; H]) -> i64 {
    const { assert!(H.is_multiple_of(TILE), "a width of whole tiles") };
    let (sums, _) = sums.as_chunks::<TILE>();
    let (weights, _) = weights.as_chunks::<TILE>();
    sums.iter()
        .zip(weights)
        .map(|(s, w)| i64::from(tile(s, w)))
        .sum()
}

/// Each step fills an array of its own, so the compiler multiplies and adds sixteen lanes at once
/// where it would take eight from a single loop. The load check bounds a block's sum inside
/// `i32`, and a tile is part of one.
#[inline]
fn tile(sums: &[i16; TILE], weights: &[i16; TILE]) -> i32 {
    let ceiling = i16::try_from(QA).unwrap_or(i16::MAX);
    let clamped: [i16; TILE] = core::array::from_fn(|i| sums[i].clamp(0, ceiling));
    let weighted: [i16; TILE] = core::array::from_fn(|i| clamped[i] * weights[i]);
    let pairs: [i32; TILE / 2] = core::array::from_fn(|i| {
        i32::from(weighted[2 * i]) * i32::from(clamped[2 * i])
            + i32::from(weighted[2 * i + 1]) * i32::from(clamped[2 * i + 1])
    });
    pairs.iter().sum()
}

#[cfg(test)]
mod tests {
    use super::round_div;

    /// Halves go away from zero on both signs, and everything short of a half goes toward it.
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
