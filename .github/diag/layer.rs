// SPDX-License-Identifier: GPL-3.0-or-later
//! Scratch forms of the output layer's block sum, compiled alone to read their vector width.

const QA: i16 = 255;

#[inline(always)]
fn v0(sums: &[i16], weights: &[i16]) -> i32 {
    sums.iter()
        .zip(weights)
        .map(|(&s, &w)| {
            let c = s.clamp(0, QA);
            i32::from(c * w) * i32::from(c)
        })
        .sum()
}

#[inline(always)]
fn v1(sums: &[i16], weights: &[i16]) -> i32 {
    let (s16, s_rest) = sums.as_chunks::<16>();
    let (w16, w_rest) = weights.as_chunks::<16>();
    let mut acc = [0_i32; 8];
    for (s, w) in s16.iter().zip(w16) {
        for j in 0..8 {
            let a = s[2 * j].clamp(0, QA);
            let b = s[2 * j + 1].clamp(0, QA);
            acc[j] += i32::from(a * w[2 * j]) * i32::from(a) + i32::from(b * w[2 * j + 1]) * i32::from(b);
        }
    }
    acc.iter().sum::<i32>() + v0(s_rest, w_rest)
}

#[inline(always)]
fn v2(sums: &[i16], weights: &[i16]) -> i32 {
    let (s16, s_rest) = sums.as_chunks::<16>();
    let (w16, w_rest) = weights.as_chunks::<16>();
    let mut acc = [0_i32; 8];
    for (s, w) in s16.iter().zip(w16) {
        let (sp, _) = s.as_chunks::<2>();
        let (wp, _) = w.as_chunks::<2>();
        for ((lane, s), w) in acc.iter_mut().zip(sp).zip(wp) {
            let a = s[0].clamp(0, QA);
            let b = s[1].clamp(0, QA);
            *lane += i32::from(a * w[0]) * i32::from(a) + i32::from(b * w[1]) * i32::from(b);
        }
    }
    acc.iter().sum::<i32>() + v0(s_rest, w_rest)
}

#[inline(always)]
fn v3(sums: &[i16], weights: &[i16]) -> i32 {
    let (s16, s_rest) = sums.as_chunks::<16>();
    let (w16, w_rest) = weights.as_chunks::<16>();
    let mut acc = [0_i32; 16];
    for (s, w) in s16.iter().zip(w16) {
        for ((lane, &s), &w) in acc.iter_mut().zip(s).zip(w) {
            let c = s.clamp(0, QA);
            *lane += i32::from(c * w) * i32::from(c);
        }
    }
    acc.iter().sum::<i32>() + v0(s_rest, w_rest)
}

#[inline(always)]
fn v4(sums: &[i16], weights: &[i16]) -> i32 {
    let (s16, s_rest) = sums.as_chunks::<16>();
    let (w16, w_rest) = weights.as_chunks::<16>();
    let mut acc = [0_i32; 8];
    for (s, w) in s16.iter().zip(w16) {
        let mut c = [0_i16; 16];
        let mut p = [0_i16; 16];
        for i in 0..16 {
            c[i] = s[i].clamp(0, QA);
            p[i] = c[i] * w[i];
        }
        for j in 0..8 {
            acc[j] += i32::from(p[2 * j]) * i32::from(c[2 * j]) + i32::from(p[2 * j + 1]) * i32::from(c[2 * j + 1]);
        }
    }
    acc.iter().sum::<i32>() + v0(s_rest, w_rest)
}

macro_rules! export {
    ($($name:ident $form:ident $h:literal)*) => {$(
        #[inline(never)]
        #[no_mangle]
        pub fn $name(sums: &[i16; $h], weights: &[i16; $h]) -> i32 {
            $form(sums, weights)
        }
    )*};
}
export! {
    form0_512 v0 512  form1_512 v1 512  form2_512 v2 512  form3_512 v3 512  form4_512 v4 512
    form0_256 v0 256  form1_256 v1 256  form2_256 v2 256  form3_256 v3 256  form4_256 v4 256
}
