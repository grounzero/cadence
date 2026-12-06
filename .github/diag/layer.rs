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

#[inline(always)]
fn v5(sums: &[i16], weights: &[i16]) -> i32 {
    let (sp, s_rest) = sums.as_chunks::<2>();
    let (wp, w_rest) = weights.as_chunks::<2>();
    sp.iter()
        .zip(wp)
        .map(|(s, w)| {
            let a = s[0].clamp(0, QA);
            let b = s[1].clamp(0, QA);
            i32::from(a * w[0]) * i32::from(a) + i32::from(b * w[1]) * i32::from(b)
        })
        .sum::<i32>()
        + v0(s_rest, w_rest)
}

#[inline(always)]
fn v6(sums: &[i16], weights: &[i16]) -> i32 {
    let (sp, s_rest) = sums.as_chunks::<2>();
    let (wp, w_rest) = weights.as_chunks::<2>();
    let mut sum = 0_i32;
    for (&[s0, s1], &[w0, w1]) in sp.iter().zip(wp) {
        let a = s0.clamp(0, QA);
        let b = s1.clamp(0, QA);
        let pa = a * w0;
        let pb = b * w1;
        sum += i32::from(pa) * i32::from(a) + i32::from(pb) * i32::from(b);
    }
    sum + v0(s_rest, w_rest)
}

#[inline(always)]
fn v7(sums: &[i16], weights: &[i16]) -> i32 {
    let (s16, s_rest) = sums.as_chunks::<16>();
    let (w16, w_rest) = weights.as_chunks::<16>();
    let mut acc = [0_i32; 8];
    for (s, w) in s16.iter().zip(w16) {
        let mut c = *s;
        for lane in &mut c {
            *lane = (*lane).clamp(0, QA);
        }
        let mut p = c;
        for (lane, &w) in p.iter_mut().zip(w) {
            *lane *= w;
        }
        let (cp, _) = c.as_chunks::<2>();
        let (pp, _) = p.as_chunks::<2>();
        for ((lane, c), p) in acc.iter_mut().zip(cp).zip(pp) {
            *lane += i32::from(p[0]) * i32::from(c[0]) + i32::from(p[1]) * i32::from(c[1]);
        }
    }
    acc.iter().sum::<i32>() + v0(s_rest, w_rest)
}

const BLOCK: usize = 512;

#[inline(always)]
fn clamped(sums: &[i16], weights: &[i16]) -> ([i16; BLOCK], [i16; BLOCK]) {
    let mut c = [0_i16; BLOCK];
    let mut p = [0_i16; BLOCK];
    for ((c, p), (&s, &w)) in c.iter_mut().zip(&mut p).zip(sums.iter().zip(weights)) {
        *c = s.clamp(0, QA);
        *p = *c * w;
    }
    (c, p)
}

#[inline(always)]
fn v8(sums: &[i16], weights: &[i16]) -> i32 {
    let (c, p) = clamped(sums, weights);
    let (cp, _) = c.as_chunks::<2>();
    let (pp, _) = p.as_chunks::<2>();
    cp.iter()
        .zip(pp)
        .map(|(c, p)| i32::from(p[0]) * i32::from(c[0]) + i32::from(p[1]) * i32::from(c[1]))
        .sum()
}

#[inline(always)]
fn v9(sums: &[i16], weights: &[i16]) -> i32 {
    let (c, p) = clamped(sums, weights);
    let (cp, _) = c.as_chunks::<2>();
    let (pp, _) = p.as_chunks::<2>();
    let mut pairs = [0_i32; BLOCK / 2];
    for (pair, (c, p)) in pairs.iter_mut().zip(cp.iter().zip(pp)) {
        *pair = i32::from(p[0]) * i32::from(c[0]) + i32::from(p[1]) * i32::from(c[1]);
    }
    pairs.iter().sum()
}

macro_rules! tiled {
    ($($sum:ident $lanes:ident $t:literal)*) => {$(
        /// Each tile's pairs summed to one number.
        #[inline(always)]
        fn $sum(sums: &[i16], weights: &[i16]) -> i32 {
            let (st, s_rest) = sums.as_chunks::<$t>();
            let (wt, w_rest) = weights.as_chunks::<$t>();
            let mut total = 0_i32;
            for (s, w) in st.iter().zip(wt) {
                let mut c = *s;
                for lane in &mut c {
                    *lane = (*lane).clamp(0, QA);
                }
                let mut p = c;
                for (lane, &w) in p.iter_mut().zip(w) {
                    *lane *= w;
                }
                let (cp, _) = c.as_chunks::<2>();
                let (pp, _) = p.as_chunks::<2>();
                let mut pairs = [0_i32; $t / 2];
                for (pair, (c, p)) in pairs.iter_mut().zip(cp.iter().zip(pp)) {
                    *pair = i32::from(p[0]) * i32::from(c[0]) + i32::from(p[1]) * i32::from(c[1]);
                }
                total += pairs.iter().sum::<i32>();
            }
            total + v0(s_rest, w_rest)
        }

        /// Each tile's pairs added lane by lane to a running set, summed once at the end.
        #[inline(always)]
        fn $lanes(sums: &[i16], weights: &[i16]) -> i32 {
            let (st, s_rest) = sums.as_chunks::<$t>();
            let (wt, w_rest) = weights.as_chunks::<$t>();
            let mut acc = [0_i32; $t / 2];
            for (s, w) in st.iter().zip(wt) {
                let mut c = *s;
                for lane in &mut c {
                    *lane = (*lane).clamp(0, QA);
                }
                let mut p = c;
                for (lane, &w) in p.iter_mut().zip(w) {
                    *lane *= w;
                }
                let (cp, _) = c.as_chunks::<2>();
                let (pp, _) = p.as_chunks::<2>();
                let mut pairs = [0_i32; $t / 2];
                for (pair, (c, p)) in pairs.iter_mut().zip(cp.iter().zip(pp)) {
                    *pair = i32::from(p[0]) * i32::from(c[0]) + i32::from(p[1]) * i32::from(c[1]);
                }
                for (a, &pair) in acc.iter_mut().zip(&pairs) {
                    *a += pair;
                }
            }
            acc.iter().sum::<i32>() + v0(s_rest, w_rest)
        }
    )*};
}
tiled! { ta ua 32  tb ub 64  tc uc 128  td ud 256 }

#[inline(always)]
fn w1(sums: &[i16], weights: &[i16]) -> i32 {
    let (s16, s_rest) = sums.as_chunks::<16>();
    let (w16, w_rest) = weights.as_chunks::<16>();
    let mut acc = [0_i32; 8];
    for (s, w) in s16.iter().zip(w16) {
        std::hint::black_box(());
        for j in 0..8 {
            let a = s[2 * j].clamp(0, QA);
            let b = s[2 * j + 1].clamp(0, QA);
            acc[j] += i32::from(a * w[2 * j]) * i32::from(a) + i32::from(b * w[2 * j + 1]) * i32::from(b);
        }
    }
    acc.iter().sum::<i32>() + v0(s_rest, w_rest)
}

#[inline(always)]
fn w4(sums: &[i16], weights: &[i16]) -> i32 {
    let (s16, s_rest) = sums.as_chunks::<16>();
    let (w16, w_rest) = weights.as_chunks::<16>();
    let mut acc = [0_i32; 8];
    for (s, w) in s16.iter().zip(w16) {
        std::hint::black_box(());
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

#[inline(always)]
fn w7(sums: &[i16], weights: &[i16]) -> i32 {
    let (s16, s_rest) = sums.as_chunks::<16>();
    let (w16, w_rest) = weights.as_chunks::<16>();
    let mut acc = [0_i32; 8];
    for (s, w) in s16.iter().zip(w16) {
        std::hint::black_box(());
        let mut c = *s;
        for lane in &mut c {
            *lane = (*lane).clamp(0, QA);
        }
        let mut p = c;
        for (lane, &w) in p.iter_mut().zip(w) {
            *lane *= w;
        }
        let (cp, _) = c.as_chunks::<2>();
        let (pp, _) = p.as_chunks::<2>();
        for ((lane, c), p) in acc.iter_mut().zip(cp).zip(pp) {
            *lane += i32::from(p[0]) * i32::from(c[0]) + i32::from(p[1]) * i32::from(c[1]);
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
    form5_512 v5 512  form6_512 v6 512  form7_512 v7 512
    form8_512 v8 512  form9_512 v9 512
    forma_512 ta 512  formb_512 tb 512  formc_512 tc 512  formd_512 td 512
    formA_512 ua 512  formB_512 ub 512  formC_512 uc 512  formD_512 ud 512
    formb_768 tb 768  formB_768 ub 768  formc_768 tc 768  formC_768 uc 768
    formw_512 w1 512  formx_512 w4 512  formy_512 w7 512  formy_768 w7 768
    form0_256 v0 256  form1_256 v1 256  form2_256 v2 256  form3_256 v3 256  form4_256 v4 256
    form5_256 v5 256  form6_256 v6 256  form7_256 v7 256  form8_256 v8 256  form9_256 v9 256  form0_768 v0 768  form5_768 v5 768
}
