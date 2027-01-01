// SPDX-License-Identifier: GPL-3.0-or-later

//! Checks the random numbers that the property tests are built on, so that a failure there points
//! at the engine and not at them.

mod support;

use support::generative as generate;

/// A failing property test can be run again only if its seed gives the same numbers.
#[test]
fn rng_is_deterministic_and_seed_separated() {
    let a: Vec<u64> = (0..8).map(|_| generate::Rng::new(1).next_u64()).collect();
    assert!(
        a.iter().all(|x| *x == a[0]),
        "same seed, different first draw"
    );

    let mut r1 = generate::Rng::new(1);
    let mut r2 = generate::Rng::new(1);
    let mut r3 = generate::Rng::new(2);
    let s1: Vec<u64> = (0..64).map(|_| r1.next_u64()).collect();
    let s2: Vec<u64> = (0..64).map(|_| r2.next_u64()).collect();
    let s3: Vec<u64> = (0..64).map(|_| r3.next_u64()).collect();
    assert_eq!(s1, s2, "the same seed gave two different streams");
    assert_ne!(s1, s3, "two seeds gave the same stream");

    let mut r = generate::Rng::new(7);
    for n in [1usize, 2, 3, 17, 218] {
        for _ in 0..1000 {
            assert!(r.below(n) < n, "below({n}) went out of range");
        }
    }
}
