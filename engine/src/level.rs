// SPDX-License-Identifier: GPL-3.0-or-later

//! The strength levels of `UCI_Elo`: a full search finds several good lines, and the move is drawn
//! from them with the worse lines less likely. Only integers are used, because `exp` on an `f64`
//! gives different results on different machines.

use cadence_core::random::splitmix64;

/// The lowest level, and the lowest value `UCI_Elo` accepts.
pub const MIN_ELO: u32 = 1000;

/// Far enough below full strength that the highest level still weakens the engine. Full strength is
/// what `UCI_LimitStrength` gives when it is off.
pub const MAX_ELO: u32 = 1800;

/// A move is drawn from the best `candidates` lines, leaving out any more than `margin` centipawns
/// below the best. A line `halving` centipawns below the best is half as likely as the best.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub candidates: usize,
    pub margin: i32,
    pub halving: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rung {
    pub elo: u32,
    pub policy: Policy,
}

/// Fixed in the code and not tunable, so that a tune cannot change what a level means. Every level
/// draws from the same lines, and `halving` was solved for so that the expected loss in centipawns
/// falls by a constant factor from one level to the next.
pub const LADDER: &[Rung] = &[
    Rung {
        elo: 1000,
        policy: Policy {
            candidates: 8,
            margin: 650,
            halving: 512,
        },
    },
    Rung {
        elo: 1200,
        policy: Policy {
            candidates: 8,
            margin: 650,
            halving: 77,
        },
    },
    Rung {
        elo: 1400,
        policy: Policy {
            candidates: 8,
            margin: 650,
            halving: 26,
        },
    },
    Rung {
        elo: 1600,
        policy: Policy {
            candidates: 8,
            margin: 650,
            halving: 12,
        },
    },
    Rung {
        elo: 1800,
        policy: Policy {
            candidates: 8,
            margin: 650,
            halving: 7,
        },
    },
];

/// A rating between two levels gets the lower one, so the engine is never stronger than was asked
/// for.
#[must_use]
pub fn policy(elo: u32) -> Policy {
    let mut chosen = LADDER[0].policy;
    for rung in LADDER {
        if elo >= rung.elo {
            chosen = rung.policy;
        }
    }
    chosen
}

/// The weight of the best line, as a fixed-point one.
pub const ONE: u64 = 1 << 20;
const STEPS: i64 = 16;

/// `ONE` divided by two to the power of `i / 16`, for the part of a deficit that is less than a
/// whole halving. The values are written out because working them out would need floating point.
const DECAY: [u64; 16] = [
    1048576, 1004120, 961548, 920782, 881744, 844361, 808563, 774282, 741455, 710020, 679917,
    651091, 623487, 597053, 571740, 547500,
];

/// Halves with every `halving` centipawns of `deficit`, down to zero.
#[must_use]
pub fn weight(deficit: i32, halving: i32) -> u64 {
    let deficit = i64::from(deficit.max(0));
    let halving = i64::from(halving.max(1));
    let steps = deficit * STEPS / halving;
    let shift = steps / STEPS;
    // The weight reaches zero long before 63 halvings, and a shift by 64 or more would overflow.
    if shift >= 63 {
        return 0;
    }
    #[allow(
        clippy::cast_sign_loss,
        reason = "both operands are non-negative by the clamps above"
    )]
    let fraction = (steps % STEPS) as usize;
    DECAY[fraction] >> shift
}

/// `seed` must come from the position and not from the process or the clock, so that a move someone
/// asks about can be reproduced.
///
/// # Panics
///
/// If `deficits` is empty.
#[must_use]
pub fn choose(deficits: &[i32], halving: i32, seed: u64) -> usize {
    assert!(!deficits.is_empty(), "no candidates to choose among");
    let weights: Vec<u64> = deficits.iter().map(|d| weight(*d, halving)).collect();
    let total: u64 = weights.iter().sum();
    // Every weight was rounded down to zero, so the best line is played.
    if total == 0 {
        return 0;
    }
    // The generator is started from the seed for this one draw and is not kept, so no earlier move
    // can affect it.
    let mut ticket = splitmix64(seed).0 % total;
    for (i, w) in weights.iter().enumerate() {
        if ticket < *w {
            return i;
        }
        ticket -= *w;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ladder_spans_the_declared_range() {
        assert_eq!(LADDER.first().map(|r| r.elo), Some(MIN_ELO));
        assert_eq!(LADDER.last().map(|r| r.elo), Some(MAX_ELO));
    }

    #[test]
    fn a_value_between_rungs_resolves_down() {
        assert_eq!(policy(1199), policy(1000));
        assert_eq!(policy(1200), LADDER[1].policy);
    }

    #[test]
    fn a_value_under_the_ladder_takes_the_bottom_rung() {
        assert_eq!(policy(0), LADDER[0].policy);
        assert_eq!(policy(MIN_ELO - 1), LADDER[0].policy);
    }

    #[test]
    fn a_value_over_the_ladder_takes_the_top_rung() {
        assert_eq!(policy(u32::MAX), LADDER[LADDER.len() - 1].policy);
    }

    #[test]
    fn the_best_line_carries_full_weight() {
        assert_eq!(weight(0, 50), ONE);
    }

    #[test]
    fn one_halving_halves_the_weight() {
        for halving in [8, 19, 34, 59] {
            let half = weight(halving, halving);
            let want = ONE / 2;
            let slack = want / 1000;
            assert!(
                half.abs_diff(want) <= slack,
                "one halving of {halving} gave {half}, wanted about {want}"
            );
        }
    }

    #[test]
    fn a_far_enough_deficit_weighs_nothing() {
        assert_eq!(weight(100_000, 8), 0);
    }

    #[test]
    fn the_weight_never_rises_with_the_deficit() {
        let mut last = u64::MAX;
        for deficit in 0..2000 {
            let w = weight(deficit, 19);
            assert!(w <= last, "weight rose at a deficit of {deficit}");
            last = w;
        }
    }

    #[test]
    fn the_same_seed_chooses_the_same_candidate() {
        let deficits = [0, 20, 45, 90];
        let first = choose(&deficits, 19, 0x1234_5678_9ABC_DEF0);
        for _ in 0..8 {
            assert_eq!(choose(&deficits, 19, 0x1234_5678_9ABC_DEF0), first);
        }
    }

    /// The expected choices were computed outside this crate, from splitmix64's first output for
    /// each seed. A build that drew differently would play other moves for the same position and
    /// level.
    #[test]
    fn the_choice_is_the_same_for_a_seed_on_every_build() {
        let pick = |seed| choose(&[0, 20, 45, 90], 19, seed);
        let chosen: Vec<usize> = (0..16).map(pick).collect();
        assert_eq!(chosen, [0, 2, 1, 1, 1, 1, 3, 0, 0, 0, 0, 1, 2, 1, 0, 0]);
    }

    #[test]
    fn a_sole_candidate_is_the_one_chosen() {
        assert_eq!(choose(&[0], 19, 7), 0);
    }

    #[test]
    fn the_best_line_is_the_answer_where_every_weight_rounds_away() {
        assert_eq!(choose(&[100_000, 100_001], 8, 99), 0);
    }

    #[test]
    fn the_choice_spreads_over_seeds_and_prefers_the_best() {
        let deficits = [0, 30, 120];
        let mut counts = [0u32; 3];
        for seed in 0..4000u64 {
            counts[choose(&deficits, 34, seed)] += 1;
        }
        assert!(
            counts.iter().all(|c| *c > 0),
            "a candidate was never chosen: {counts:?}"
        );
        assert!(
            counts[0] > counts[1] && counts[1] > counts[2],
            "the choice did not fall away with the deficit: {counts:?}"
        );
    }
}
