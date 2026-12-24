// SPDX-License-Identifier: GPL-3.0-or-later

//! Checks that the pinned trainer's limit on each weight keeps a net inside the loader's bounds for
//! one weight, one accumulator lane and one perspective's output sum.

use bullet_lib::nn::optimiser::AdamWParams;
use cadence_nnue::net::OUTPUT_BLOCK;
use cadence_nnue::net::{QA, QB};
use cadence_nnue::{HIDDEN, WIDE, WIDER};
use cadence_train::export::output_clip;

/// A lane sums at most one weight for each piece on the board.
const MAX_ACTIVE: i64 = 32;

#[expect(
    clippy::cast_precision_loss,
    reason = "the scales are `QA` and `QB`, which an f32 holds exactly"
)]
fn quantised(weight: f32, scale: i32) -> i64 {
    (weight * scale as f32).round() as i64
}

/// Every bound below rests on the pinned trainer's optimiser clipping each weight to 1.98 either
/// way. A version that clipped at another value must fail here.
#[test]
fn the_trainers_clip_is_the_one_read_at_its_pin() {
    let params = AdamWParams::default();
    assert!((params.max_weight - 1.98).abs() < f32::EPSILON);
    assert!((params.min_weight + 1.98).abs() < f32::EPSILON);
}

/// A clipped output weight quantises to at most 127, the most the loader allows for one. A lane
/// adds up to 32 feature weights and a bias, and must stay inside an `i16`.
#[test]
fn the_clip_holds_each_weight_and_lane_inside_the_loader() {
    let clip = AdamWParams::default().max_weight;
    assert_eq!(quantised(clip, QB), 127);
    let lane = (MAX_ACTIVE + 1) * quantised(clip, QA);
    assert!(lane <= i64::from(i16::MAX), "a lane could reach {lane}");
}

/// With every weight at the limit, one perspective's sum fits in an `i32` and both together do not.
/// That is why the evaluation adds the two in `i64`.
#[test]
fn the_clip_holds_each_perspectives_output_sum() {
    let clip = AdamWParams::default().max_weight;
    let weights = i64::try_from(HIDDEN).expect("a count");
    let one = weights * quantised(clip, QB) * i64::from(QA * QA);
    assert!(one <= i64::from(i32::MAX), "one perspective reaches {one}");
    assert!(
        2 * one > i64::from(i32::MAX),
        "both together fit i32 at {}",
        2 * one
    );
}

/// At 512 lanes the optimiser's own limit of 1.98 would let a perspective's sum overflow an `i32`.
/// The recipe's limit of 1.0 quantises to 64, which keeps it inside.
#[test]
fn the_wide_clip_holds_each_perspectives_output_sum() {
    assert_eq!(output_clip(HIDDEN), None);
    let clip = output_clip(WIDE).expect("the wide recipe clips its output layer");
    assert_eq!(quantised(clip, QB), 64);
    let weights = i64::try_from(WIDE).expect("a count");
    let one = weights * quantised(clip, QB) * i64::from(QA * QA);
    assert!(one <= i64::from(i32::MAX), "one perspective reaches {one}");
    let unclipped = weights * quantised(AdamWParams::default().max_weight, QB) * i64::from(QA * QA);
    assert!(
        unclipped > i64::from(i32::MAX),
        "the optimiser's own clip fits at {unclipped}"
    );
}

/// The engine sums a wider net's output layer in blocks of 512 lanes, so the limit that holds one
/// block holds them all.
#[test]
fn the_third_width_takes_the_wide_clip_for_each_block() {
    assert_eq!(output_clip(WIDER), output_clip(WIDE));
    let clip = output_clip(WIDER).expect("the third width clips its output layer");
    let block = i64::try_from(OUTPUT_BLOCK.min(WIDER)).expect("a count");
    let one = block * quantised(clip, QB) * i64::from(QA * QA);
    assert!(one <= i64::from(i32::MAX), "one block reaches {one}");
}
