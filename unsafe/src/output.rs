// SPDX-License-Identifier: GPL-3.0-or-later

//! The sum that the neural network's output layer is made of. Where the build has AVX2 it is worked
//! out sixteen values at a time in 256-bit registers, and [`output_dot_twin`] is the safe version
//! that it must always agree with.

/// How many `i16` values one 256-bit register holds. Each of those places is called a lane.
pub const LANES: usize = 16;

/// Adds up `c * w * c` over all lanes, where `c` is the lane's value from `sums` limited to
/// `[0, ceiling]` and `c * w` is taken in `i16`. A length that is not a multiple of [`LANES`], or a
/// build without AVX2, uses the twin.
///
/// The contract: for a `ceiling` of 0 or more and slices of equal length, whose every `c * w` fits
/// an `i16` and whose total of `|c * w * c|` fits an `i32`, the result is exactly the twin's.
///
/// # Panics
///
/// If the slices differ in length. The twin also panics on a negative `ceiling` and, in a debug
/// build, on an overflow, both of which the contract rules out.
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

/// The safe twin of [`output_dot`], which does the same arithmetic one lane at a time.
#[inline]
#[must_use]
pub fn output_dot_twin(sums: &[i16], weights: &[i16], ceiling: i16) -> i32 {
    sums.iter()
        .zip(weights)
        .map(|(&s, &w)| lane(s, w, ceiling))
        .sum()
}

#[inline]
fn lane(s: i16, w: i16, ceiling: i16) -> i32 {
    let c = s.clamp(0, ceiling);
    i32::from(c * w) * i32::from(c)
}

/// Gives only whole blocks of sixteen lanes and leaves out any lanes after the last one. Each block
/// lies inside its slice, which is what makes the loads in `wide` safe.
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

/// Multiplies by the weight first, because the contract says that this product fits in 16 bits. The
/// second multiplication then adds neighbouring pairs into 32 bits, which leaves eight sums to add
/// together at the end.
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

    /// Gives the same numbers for the same seed, so that every run checks the same lanes.
    fn stream(seed: u64) -> impl FnMut() -> u64 {
        let mut state = seed;
        move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        }
    }

    /// The check on loading a net allows an output weight of up to 127 in size, and a block's
    /// weights whose sizes add up to `MOST` or less, so that the block's sum fits an `i32`.
    const LARGEST: i16 = 127;
    const MOST: i32 = i32::MAX / (255 * 255);

    /// Draws each weight up to `LARGEST` in size for as long as the sizes add up to `MOST` or less,
    /// then gives zeros. The order is turned by a random amount, so that the zeros can be anywhere.
    fn weights(len: usize, next: &mut impl FnMut() -> u64) -> Vec<i16> {
        let mut left = MOST;
        let mut out: Vec<i16> = (0..len)
            .map(|_| {
                let w = i16::try_from(next() % 255).expect("below 255") - LARGEST;
                if i32::from(w).abs() > left {
                    return 0;
                }
                left -= i32::from(w).abs();
                w
            })
            .collect();
        if len > 0 {
            out.rotate_left(usize::try_from(next() % 1024).expect("below 1024") % len);
        }
        out
    }

    /// The sums go past both ends of the clamp.
    fn lanes(len: usize, seed: u64) -> (Vec<i16>, Vec<i16>) {
        let mut next = stream(seed);
        let sums = (0..len)
            .map(|_| i16::try_from(next() % 700).expect("below 700") - 200)
            .collect();
        (sums, weights(len, &mut next))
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

    /// Every lane is at the top of the clamp. The first block has the largest weight that all 512
    /// lanes can have, and the second has the largest single weights until no more fit.
    #[test]
    fn the_largest_allowed_sums_match_the_twin() {
        let full = usize::try_from(MOST).expect("positive") / 127;
        let mut single = vec![0_i16; 512];
        single[512 - full..].fill(LARGEST);
        single[0] = i16::try_from(MOST % 127).expect("below 127");
        for magnitudes in [vec![64_i16; 512], single] {
            for sign in [1, -1] {
                let s = vec![i16::MAX; 512];
                let w: Vec<i16> = magnitudes.iter().map(|m| m * sign).collect();
                let want = 255 * 255 * w.iter().map(|&w| i32::from(w)).sum::<i32>();
                assert_eq!(output_dot(&s, &w, 255), want);
                assert_eq!(output_dot_twin(&s, &w, 255), want);
            }
        }
    }

    #[test]
    fn a_lane_below_zero_counts_nothing() {
        let s = vec![-1_i16; 64];
        let w = vec![64_i16; 64];
        assert_eq!(output_dot(&s, &w, 255), 0);
    }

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

    /// This is the fuzzing that `unsafe` code needs when it takes data.
    #[test]
    fn random_inputs_within_the_contract_match_the_twin() {
        let mut next = stream(0x5eed_0001);
        let cases = if cfg!(miri) { 16 } else { 4000 };
        for case in 0..cases {
            let len = usize::try_from(next() % 1100).expect("a small length");
            let s: Vec<i16> = (0..len)
                .map(|_| i16::from_le_bytes([next().to_le_bytes()[0], next().to_le_bytes()[0]]))
                .collect();
            let w = weights(len, &mut next);
            assert_eq!(
                output_dot(&s, &w, 255),
                output_dot_twin(&s, &w, 255),
                "case {case}, {len} lanes"
            );
        }
    }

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
    use super::{LANES, lane, output_dot, output_dot_twin, steps};

    /// The largest size of one output weight that the check on loading a net allows.
    const LARGEST: i16 = 127;
    /// The most that one lane adds for each unit of its weight's size.
    const SHARE: u32 = 255 * 255;

    /// Proves that no product or sum overflows in one step of sixteen lanes, whatever weights a net
    /// loads with. Kani runs the twin and not `wide`.
    #[kani::proof]
    #[kani::unwind(17)]
    fn no_step_overflows_with_the_weights_a_net_can_load() {
        let sums: [i16; LANES] = kani::any();
        let weights: [i16; LANES] = kani::any();
        for &w in &weights {
            kani::assume((-LARGEST..=LARGEST).contains(&w));
        }
        let got = output_dot(&sums, &weights, 255);
        assert!(got == output_dot_twin(&sums, &weights, 255));
        assert!(got.unsigned_abs() <= 16 * 255 * 255 * 127);
    }

    /// Proves that a lane's product fits an `i16`, and that the lane adds no more than its weight's
    /// share of the block's limit.
    #[kani::proof]
    fn a_lane_adds_no_more_than_its_weights_share() {
        let (s, w): (i16, i16) = (kani::any(), kani::any());
        kani::assume((-LARGEST..=LARGEST).contains(&w));
        let size = u32::from(w.unsigned_abs());
        assert!(lane(s, w, 255).unsigned_abs() <= SHARE * size);
    }

    /// Proves that two parts of a block, each a lane or a sum of lanes, add without overflow while
    /// their shares add up to `i32::MAX` or less, as the check on loading a net ensures. Each
    /// addition in the twin, and each pair, running sum or fold in `wide`, joins two such parts.
    #[kani::proof]
    fn two_parts_within_their_shares_never_overflow() {
        let (one, other): (i32, i32) = (kani::any(), kani::any());
        let (one_share, other_share): (u32, u32) = (kani::any(), kani::any());
        kani::assume(one.unsigned_abs() <= one_share && other.unsigned_abs() <= other_share);
        let shares = one_share.checked_add(other_share);
        kani::assume(shares.is_some_and(|shares| shares <= i32::MAX.unsigned_abs()));
        let sum = one.checked_add(other);
        assert!(sum.is_some_and(|sum| Some(sum.unsigned_abs()) <= shares));
    }

    /// Proves that every block `wide` loads lies inside its slice, and that there is one block for
    /// each whole step. It covers slices of equal length up to four steps, whole or not.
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
