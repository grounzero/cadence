// SPDX-License-Identifier: GPL-3.0-or-later

//! A timing instrument for the output layer's forms in safe code, never part of the engine.
//! Every form must give the sum today's loop gives, or the run stops.

use std::hint::black_box;
use std::time::Instant;

const CEIL: i16 = 255;
const H: usize = 512;

type Form = fn(&[i16; H], &[i16; H]) -> i32;

#[inline(never)]
fn form_now(sums: &[i16; H], weights: &[i16; H]) -> i32 {
    sums.iter()
        .zip(weights)
        .map(|(&s, &w)| {
            let c = s.clamp(0, CEIL);
            i32::from(c * w) * i32::from(c)
        })
        .sum()
}

#[inline(always)]
fn pairs(c: &[i16; 16], p: &[i16; 16]) -> [i32; 8] {
    core::array::from_fn(|j| {
        i32::from(p[2 * j]) * i32::from(c[2 * j])
            + i32::from(p[2 * j + 1]) * i32::from(c[2 * j + 1])
    })
}

#[inline(never)]
fn block_pairs(c: &[[i16; 16]; 4], p: &[[i16; 16]; 4], partial: &mut [i32; 8]) {
    let m = [
        pairs(&c[0], &p[0]),
        pairs(&c[1], &p[1]),
        pairs(&c[2], &p[2]),
        pairs(&c[3], &p[3]),
    ];
    for j in 0..8 {
        partial[j] += m[0][j] + m[1][j] + m[2][j] + m[3][j];
    }
}

/// Clamp and weight into two whole arrays, then the pair sums over them 64 lanes a call.
#[inline(never)]
fn form_two_pass(sums: &[i16; H], weights: &[i16; H]) -> i32 {
    let mut clamped = [0_i16; H];
    let mut weighted = [0_i16; H];
    for i in 0..H {
        clamped[i] = sums[i].clamp(0, CEIL);
        weighted[i] = clamped[i] * weights[i];
    }
    let (c16, _) = clamped.as_chunks::<16>();
    let (p16, _) = weighted.as_chunks::<16>();
    let (c64, _) = c16.as_chunks::<4>();
    let (p64, _) = p16.as_chunks::<4>();
    let mut partial = [0_i32; 8];
    for (c, p) in c64.iter().zip(p64) {
        block_pairs(c, p, &mut partial);
    }
    partial.iter().sum()
}

/// The two passes kept to 64 lanes of stack at a time, so nothing leaves the first cache lines.
#[inline(never)]
fn form_block_local(sums: &[i16; H], weights: &[i16; H]) -> i32 {
    let (s64, _) = sums.as_chunks::<64>();
    let (w64, _) = weights.as_chunks::<64>();
    let mut partial = [0_i32; 8];
    for (s, w) in s64.iter().zip(w64) {
        let mut clamped = [0_i16; 64];
        let mut weighted = [0_i16; 64];
        for i in 0..64 {
            let c = s[i].clamp(0, CEIL);
            clamped[i] = c;
            weighted[i] = c * w[i];
        }
        let (c16, _) = clamped.as_chunks::<16>();
        let (p16, _) = weighted.as_chunks::<16>();
        let (c64, _) = c16.as_chunks::<4>();
        let (p64, _) = p16.as_chunks::<4>();
        block_pairs(&c64[0], &p64[0], &mut partial);
    }
    partial.iter().sum()
}

/// The block-local form with its two arrays built whole, so nothing is zeroed first.
#[inline(never)]
fn form_block_built(sums: &[i16; H], weights: &[i16; H]) -> i32 {
    let (s64, _) = sums.as_chunks::<64>();
    let (w64, _) = weights.as_chunks::<64>();
    let mut partial = [0_i32; 8];
    for (s, w) in s64.iter().zip(w64) {
        let clamped: [i16; 64] = core::array::from_fn(|i| s[i].clamp(0, CEIL));
        let weighted: [i16; 64] = core::array::from_fn(|i| clamped[i] * w[i]);
        let (c16, _) = clamped.as_chunks::<16>();
        let (p16, _) = weighted.as_chunks::<16>();
        let (c64, _) = c16.as_chunks::<4>();
        let (p64, _) = p16.as_chunks::<4>();
        block_pairs(&c64[0], &p64[0], &mut partial);
    }
    partial.iter().sum()
}

#[inline(never)]
fn block_sums(c: &[[i16; 16]; 4], p: &[[i16; 16]; 4]) -> [i32; 8] {
    let m = [
        pairs(&c[0], &p[0]),
        pairs(&c[1], &p[1]),
        pairs(&c[2], &p[2]),
        pairs(&c[3], &p[3]),
    ];
    core::array::from_fn(|j| m[0][j] + m[1][j] + m[2][j] + m[3][j])
}

/// The built form with each block's sums returned and added by the caller, off the stack.
#[inline(never)]
fn form_block_returned(sums: &[i16; H], weights: &[i16; H]) -> i32 {
    let (s64, _) = sums.as_chunks::<64>();
    let (w64, _) = weights.as_chunks::<64>();
    let mut partial = [0_i32; 8];
    for (s, w) in s64.iter().zip(w64) {
        let clamped: [i16; 64] = core::array::from_fn(|i| s[i].clamp(0, CEIL));
        let weighted: [i16; 64] = core::array::from_fn(|i| clamped[i] * w[i]);
        let (c16, _) = clamped.as_chunks::<16>();
        let (p16, _) = weighted.as_chunks::<16>();
        let (c64, _) = c16.as_chunks::<4>();
        let (p64, _) = p16.as_chunks::<4>();
        let m = block_sums(&c64[0], &p64[0]);
        for j in 0..8 {
            partial[j] += m[j];
        }
    }
    partial.iter().sum()
}

#[inline(never)]
fn pairs_out(c: &[i16; 16], p: &[i16; 16], partial: &mut [i32; 8]) {
    let m = pairs(c, p);
    for j in 0..8 {
        partial[j] += m[j];
    }
}

/// One call for every 16 lanes, its two inputs written to the stack first.
#[inline(never)]
fn form_call_16(sums: &[i16; H], weights: &[i16; H]) -> i32 {
    let (s16, _) = sums.as_chunks::<16>();
    let (w16, _) = weights.as_chunks::<16>();
    let mut partial = [0_i32; 8];
    for (s, w) in s16.iter().zip(w16) {
        let c: [i16; 16] = core::array::from_fn(|i| s[i].clamp(0, CEIL));
        let p: [i16; 16] = core::array::from_fn(|i| c[i] * w[i]);
        pairs_out(&c, &p, &mut partial);
    }
    partial.iter().sum()
}

/// Sixteen lanes a step into eight partial sums, all in one function.
#[inline(never)]
fn form_eight_sums(sums: &[i16; H], weights: &[i16; H]) -> i32 {
    let (s16, _) = sums.as_chunks::<16>();
    let (w16, _) = weights.as_chunks::<16>();
    let mut partial = [0_i32; 8];
    for (s, w) in s16.iter().zip(w16) {
        let c: [i16; 16] = core::array::from_fn(|i| s[i].clamp(0, CEIL));
        let p: [i16; 16] = core::array::from_fn(|i| c[i] * w[i]);
        let m = pairs(&c, &p);
        for j in 0..8 {
            partial[j] += m[j];
        }
    }
    partial.iter().sum()
}

/// Two lanes an iteration, so eight iterations are one 256-bit register of lanes.
#[inline(never)]
fn form_pair_loop(sums: &[i16; H], weights: &[i16; H]) -> i32 {
    let (s2, _) = sums.as_chunks::<2>();
    let (w2, _) = weights.as_chunks::<2>();
    s2.iter()
        .zip(w2)
        .map(|(s, w)| {
            let c0 = s[0].clamp(0, CEIL);
            let c1 = s[1].clamp(0, CEIL);
            i32::from(c0 * w[0]) * i32::from(c0) + i32::from(c1 * w[1]) * i32::from(c1)
        })
        .sum()
}

/// Today's loop over each half of the lanes, the two sums independent.
#[inline(never)]
fn form_two_halves(sums: &[i16; H], weights: &[i16; H]) -> i32 {
    let half = |s: &[i16], w: &[i16]| -> i32 {
        s.iter()
            .zip(w)
            .map(|(&s, &w)| {
                let c = s.clamp(0, CEIL);
                i32::from(c * w) * i32::from(c)
            })
            .sum()
    };
    let (s0, s1) = sums.split_at(H / 2);
    let (w0, w1) = weights.split_at(H / 2);
    half(s0, w0) + half(s1, w1)
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A value in `low..=high`.
    fn within(&mut self, low: i16, high: i16) -> i16 {
        let span = u64::try_from(i32::from(high) - i32::from(low) + 1).unwrap_or(1);
        let step = i16::try_from(self.next() % span).unwrap_or(0);
        low + step
    }
}

const FORMS: [(&str, Form); 9] = [
    ("now", form_now),
    ("two_pass", form_two_pass),
    ("block_local", form_block_local),
    ("block_built", form_block_built),
    ("block_returned", form_block_returned),
    ("call_16", form_call_16),
    ("eight_sums", form_eight_sums),
    ("pair_loop", form_pair_loop),
    ("two_halves", form_two_halves),
];

const INPUTS: usize = 64;
const CALLS: usize = 2_000_000;
const ROUNDS: usize = 11;

fn main() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut sums = vec![[0_i16; H]; INPUTS];
    let mut weights = vec![[0_i16; H]; INPUTS];
    for i in 0..INPUTS {
        for j in 0..H {
            sums[i][j] = rng.within(-400, 700);
            weights[i][j] = rng.within(-64, 64);
        }
    }
    for i in 0..INPUTS {
        let want = form_now(&sums[i], &weights[i]);
        for (name, form) in FORMS {
            let got = form(&sums[i], &weights[i]);
            assert_eq!(got, want, "{name} disagrees on input {i}");
        }
    }
    println!("every form agrees with today's loop on {INPUTS} inputs");

    let mut times = vec![Vec::with_capacity(ROUNDS); FORMS.len()];
    for round in 0..ROUNDS {
        for step in 0..FORMS.len() {
            let at = (step + round) % FORMS.len();
            let form = FORMS[at].1;
            let start = Instant::now();
            let mut total = 0_i64;
            for call in 0..CALLS {
                let i = call % INPUTS;
                total += i64::from(form(black_box(&sums[i]), black_box(&weights[i])));
            }
            black_box(total);
            let nanos = start.elapsed().as_nanos();
            times[at].push(nanos as f64 / CALLS as f64);
        }
    }
    let median = |xs: &mut Vec<f64>| {
        xs.sort_by(|a, b| a.total_cmp(b));
        xs[xs.len() / 2]
    };
    let base = median(&mut times[0]);
    println!("form            median ns   min ns   max ns   against now");
    for (at, (name, _)) in FORMS.iter().enumerate() {
        let m = median(&mut times[at]);
        let (low, high) = (times[at][0], times[at][ROUNDS - 1]);
        println!("{name:<15}{m:>10.2} {low:>8.2} {high:>8.2} {:>10.3}", m / base);
    }
}
