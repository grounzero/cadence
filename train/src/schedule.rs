// SPDX-License-Identifier: GPL-3.0-or-later

//! How the learning rate and the weight on game results change over a run. The rate falls along a
//! cosine or in steps, between the same two values.

use bullet_lib::trainer::schedule::lr::{CosineDecayLR, StepLR};
use bullet_lib::trainer::schedule::wdl::LinearWDL;

pub const INITIAL_LR: f32 = 0.001;
/// The first rate multiplied by 0.3 five times, which is where the steps also end in a run of 26
/// superbatches or more.
pub const FINAL_LR: f32 = INITIAL_LR * 0.3 * 0.3 * 0.3 * 0.3 * 0.3;
const GAMMA: f32 = 0.3;
const STEPS: usize = 5;

#[must_use]
pub fn cosine(superbatches: usize) -> CosineDecayLR {
    cosine_from(INITIAL_LR, superbatches)
}

/// For a run that continues a finished net, which should start near the rate that net's own run
/// ended at.
#[must_use]
pub fn cosine_from(initial: f32, superbatches: usize) -> CosineDecayLR {
    CosineDecayLR {
        initial_lr: initial,
        final_lr: FINAL_LR,
        final_superbatch: superbatches,
    }
}

/// The weight on the game result moves in a straight line from the first superbatch to the last.
/// Two equal ends give a constant share, exact to the bit.
#[must_use]
pub fn share(start: f32, end: f32) -> LinearWDL {
    LinearWDL { start, end }
}

/// Takes the same five falls as steps, so a run of 26 superbatches or more ends at the same rate as
/// the cosine and differs only in the shape of the fall. A shorter run may end after fewer falls,
/// as one of 10, 20 or 25 does.
#[must_use]
pub fn stepped(superbatches: usize) -> StepLR {
    StepLR {
        start: INITIAL_LR,
        gamma: GAMMA,
        step: superbatches.div_ceil(STEPS + 1).max(1),
    }
}
