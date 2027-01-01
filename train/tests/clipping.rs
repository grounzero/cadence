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

/// One perspective's sum must fit in an `i32`. The evaluation adds the two in `i64`, because both
/// together do not. At 256 lanes the optimiser's own limit of 1.98 keeps the sum inside. From 512
/// lanes it would not, so the recipe's limit of 1.0 quantises to 64. The engine sums a wider net in
/// blocks of 512 lanes, so the limit that holds one block holds them all.
#[test]
fn the_clip_holds_each_perspectives_output_sum_at_each_width() {
    let own = quantised(AdamWParams::default().max_weight, QB);
    for (hidden, recipe) in [(HIDDEN, None), (WIDE, Some(64)), (WIDER, Some(64))] {
        let limit = output_clip(hidden).map(|c| quantised(c, QB));
        assert_eq!(limit, recipe, "{hidden}");
        let lanes = i64::try_from(OUTPUT_BLOCK.min(hidden)).expect("a count");
        let sum = |weight: i64| lanes * weight * i64::from(QA * QA);
        let one = sum(recipe.unwrap_or(own));
        assert!(one <= i64::from(i32::MAX), "{hidden}: {one}");
        let over = if recipe.is_some() { sum(own) } else { 2 * one };
        assert!(over > i64::from(i32::MAX), "{hidden}: {over} fits");
    }
    assert_eq!(output_clip(WIDER), output_clip(WIDE));
}
