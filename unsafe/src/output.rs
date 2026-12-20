// SPDX-License-Identifier: GPL-3.0-or-later

//! The output layer's weighted sum of squared clamped lanes, sixteen lanes a step in 256-bit
//! registers where the build has AVX2, with [`output_dot_twin`] as the safe reference everywhere.

/// Lanes of `i16` in one 256-bit register.
pub const LANES: usize = 16;

/// The sum over lanes of `c * w * c`, each `c` the lane's sum clamped to `[0, ceiling]` and each
/// `c * w` taken in `i16`; slices of other lengths or builds without AVX2 take the twin.
///
/// The contract: for slices of equal length whose every `c * w` fits an `i16` and whose total of
/// `|c * w * c|` fits an `i32`, the result is exactly the twin's.
///
/// # Panics
///
/// If the slices differ in length. The twin panics, in a debug build, on an overflow the contract
/// excludes.
#[inline]
#[must_use]
pub fn output_dot(sums: &[i16], weights: &[i16], ceiling: i16) -> i32 {
    assert!(sums.len() == weights.len(), "a weight for every lane");
    #[cfg(all(target_arch = "x86_64", target_feature = "avx2", not(kani)))]
    if sums.len().is_multiple_of(LANES) {
        // SAFETY: `wide` needs only AVX2, which this build compiles in, as the `cfg` above checks.
        return unsafe { wide(sums, weights, ceiling) };
    }
    output_dot_twin(sums, weights, ceiling)
}

/// The safe twin of [`output_dot`]: the same arithmetic one lane at a time, in the order the
/// output layer has always summed it.
#[inline]
#[must_use]
pub fn output_dot_twin(sums: &[i16], weights: &[i16], ceiling: i16) -> i32 {
    sums.iter()
        .zip(weights)
        .map(|(&s, &w)| {
            let c = s.clamp(0, ceiling);
            i32::from(c * w) * i32::from(c)
        })
        .sum()
}

/// The blocks of sixteen lanes the wide form loads, step by step, from the front of both slices:
/// whole steps only, each block a part of its slice.
#[cfg(any(kani, test, all(target_arch = "x86_64", target_feature = "avx2")))]
#[inline]
fn steps<'a>(
    sums: &'a [i16],
    weights: &'a [i16],
) -> impl Iterator<Item = (&'a [i16; LANES], &'a [i16; LANES])> {
    sums.as_chunks::<LANES>()
        .0
        .iter()
        .zip(weights.as_chunks::<LANES>().0)
}

/// Sixteen lanes a step: clamp, multiply by the weight in 16 bits, multiply by the clamp again
/// with adjacent pairs added into 32 bits, and accumulate; the eight sums are added at the end.
#[cfg(all(target_arch = "x86_64", target_feature = "avx2", not(kani)))]
#[target_feature(enable = "avx2")]
#[inline]
#[expect(
    clippy::cast_ptr_alignment,
    reason = "the loads are the unaligned kind, which read 32 bytes at any address"
)]
fn wide(sums: &[i16], weights: &[i16], ceiling: i16) -> i32 {
    use core::arch::x86_64::{
        __m256i, _mm_add_epi32, _mm_cvtsi128_si32, _mm_shuffle_epi32, _mm256_add_epi32,
        _mm256_castsi256_si128, _mm256_extracti128_si256, _mm256_loadu_si256, _mm256_madd_epi16,
        _mm256_max_epi16, _mm256_min_epi16, _mm256_mullo_epi16, _mm256_set1_epi16,
        _mm256_setzero_si256,
    };
    let floor = _mm256_setzero_si256();
    let top = _mm256_set1_epi16(ceiling);
    let mut total = _mm256_setzero_si256();
    for (s, w) in steps(sums, weights) {
        // SAFETY: `s` is a block of sixteen `i16` inside `sums`, which `steps` is proved to give,
        // and this unaligned load reads exactly its 32 bytes.
        let s = unsafe { _mm256_loadu_si256(s.as_ptr().cast::<__m256i>()) };
        // SAFETY: `w` is a block of sixteen `i16` inside `weights`, which `steps` is proved to
        // give, and this unaligned load reads exactly its 32 bytes.
        let w = unsafe { _mm256_loadu_si256(w.as_ptr().cast::<__m256i>()) };
        let c = _mm256_min_epi16(_mm256_max_epi16(s, floor), top);
        total = _mm256_add_epi32(total, _mm256_madd_epi16(_mm256_mullo_epi16(c, w), c));
    }
    let half = _mm_add_epi32(
        _mm256_castsi256_si128(total),
        _mm256_extracti128_si256::<1>(total),
    );
    let quarter = _mm_add_epi32(half, _mm_shuffle_epi32::<0b0100_1110>(half));
    _mm_cvtsi128_si32(_mm_add_epi32(
        quarter,
        _mm_shuffle_epi32::<0b1011_0001>(quarter),
    ))
}

#[cfg(test)]
mod tests {
    use super::{LANES, output_dot, output_dot_twin, steps};

    /// A fixed stream of words, so every run checks the same lanes.
    fn stream(seed: u64) -> impl FnMut() -> u64 {
        let mut state = seed;
        move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        }
    }

    /// Sums across the clamp's both ends and weights up to 64 in size, the load check's bound for
    /// a full block of 512 lanes.
    fn lanes(len: usize, seed: u64) -> (Vec<i16>, Vec<i16>) {
        let mut next = stream(seed);
        let mut draw = |span: u64| i16::try_from(next() % span).expect("a span inside i16");
        let sums = (0..len).map(|_| draw(700) - 200).collect();
        let weights = (0..len).map(|_| draw(129) - 64).collect();
        (sums, weights)
    }

    #[test]
    fn every_whole_length_matches_the_twin() {
        for steps in 1..=48 {
            for seed in 1..=4 {
                let at = u64::try_from(steps).expect("a small count");
                let (s, w) = lanes(steps * LANES, seed * 7919 + at);
                assert_eq!(
                    output_dot(&s, &w, 255),
                    output_dot_twin(&s, &w, 255),
                    "{steps} steps"
                );
            }
        }
    }

    /// Every lane at the clamp's top with the largest weight, the sum the load check allows at most.
    #[test]
    fn the_largest_allowed_sum_matches_the_twin() {
        for weight in [64_i16, -64] {
            let s = vec![i16::MAX; 512];
            let w = vec![weight; 512];
            let want = 255 * 255 * i32::from(weight) * 512;
            assert_eq!(output_dot(&s, &w, 255), want);
            assert_eq!(output_dot_twin(&s, &w, 255), want);
        }
    }

    /// Lanes below the floor count nothing, whatever their weight.
    #[test]
    fn a_lane_below_zero_counts_nothing() {
        let s = vec![-1_i16; 64];
        let w = vec![64_i16; 64];
        assert_eq!(output_dot(&s, &w, 255), 0);
    }

    /// A length that is not whole steps takes the twin, and so agrees with it.
    #[test]
    fn a_partial_length_takes_the_twin() {
        for len in [1, 15, 17, 100] {
            let (s, w) = lanes(len, u64::try_from(len).expect("a small count"));
            assert_eq!(
                output_dot(&s, &w, 255),
                output_dot_twin(&s, &w, 255),
                "{len} lanes"
            );
        }
    }

    /// Other ceilings clamp alike in both forms.
    #[test]
    fn each_ceiling_clamps_alike() {
        let (s, w) = lanes(256, 11);
        for ceiling in [0, 1, 127, 255] {
            assert_eq!(
                output_dot(&s, &w, ceiling),
                output_dot_twin(&s, &w, ceiling)
            );
        }
    }

    /// Random lengths, sums across the whole range and the largest weights the contract allows at
    /// each length, the primitive against its twin every time: the fuzzing 2.6 asks of a primitive
    /// that takes input.
    #[test]
    fn random_inputs_within_the_contract_match_the_twin() {
        let mut next = stream(0x5eed_0001);
        let cases = if cfg!(miri) { 16 } else { 4000 };
        let to_i16 = |word: u64, span: i64| {
            let low =
                i64::try_from(word % u64::try_from(2 * span + 1).expect("a span")).expect("small");
            i16::try_from(low - span).expect("inside i16")
        };
        for case in 0..cases {
            let len = usize::try_from(next() % 1100).expect("a small length");
            let lanes = i64::try_from(len.max(1)).expect("a small length");
            let span = (i64::from(i32::MAX) / (255 * 255 * lanes)).min(64);
            let s: Vec<i16> = (0..len).map(|_| to_i16(next(), 32767)).collect();
            let w: Vec<i16> = (0..len).map(|_| to_i16(next(), span)).collect();
            assert_eq!(
                output_dot(&s, &w, 255),
                output_dot_twin(&s, &w, 255),
                "case {case}, {len} lanes"
            );
        }
    }

    /// The blocks are the slices' whole steps, in order and side by side, and a partial step is
    /// left out.
    #[test]
    fn the_steps_are_the_whole_blocks_in_order() {
        let s: Vec<i16> = (0..40).collect();
        let w: Vec<i16> = (100..140).collect();
        let blocks: Vec<_> = steps(&s, &w).collect();
        assert_eq!(blocks.len(), 2);
        assert_eq!((blocks[1].0[0], blocks[1].1[15]), (16, 131));
    }

    #[test]
    #[should_panic(expected = "a weight for every lane")]
    fn slices_of_different_lengths_are_refused() {
        let _ = output_dot(&[0; 16], &[0; 32], 255);
    }
}

#[cfg(kani)]
mod proofs {
    use super::{LANES, output_dot, output_dot_twin, steps};

    /// The contract on one whole step of sixteen lanes, under Kani where the wide form is the
    /// twin: within the load check's bounds no product or sum overflows, which Kani checks at
    /// every operation, so the sum is exact.
    #[kani::proof]
    #[kani::unwind(17)]
    fn no_lane_overflows_within_the_load_checks_bounds() {
        let sums: [i16; LANES] = kani::any();
        let weights: [i16; LANES] = kani::any();
        for &w in &weights {
            kani::assume((-64..=64).contains(&w));
        }
        let got = output_dot(&sums, &weights, 255);
        assert!(got == output_dot_twin(&sums, &weights, 255));
        assert!(got.unsigned_abs() <= 16 * 255 * 255 * 64);
    }

    /// Every block the wide form loads lies inside its slice, for slices of equal length up to
    /// four steps, whole or not, and there is one block a whole step.
    #[kani::proof]
    #[kani::unwind(6)]
    fn every_load_stays_inside_both_slices() {
        let sums: [i16; 4 * LANES] = kani::any();
        let weights: [i16; 4 * LANES] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= 4 * LANES);
        let (sums, weights) = (&sums[..len], &weights[..len]);
        let bytes = 2 * LANES;
        let mut blocks = 0;
        for (s, w) in steps(sums, weights) {
            let (s_at, w_at) = (s.as_ptr() as usize, w.as_ptr() as usize);
            let (s_base, w_base) = (sums.as_ptr() as usize, weights.as_ptr() as usize);
            assert!(s_at >= s_base && s_at + bytes <= s_base + 2 * len);
            assert!(w_at >= w_base && w_at + bytes <= w_base + 2 * len);
            assert!(s_at - s_base == w_at - w_base);
            blocks += 1;
        }
        assert!(blocks == len / LANES);
    }
}
