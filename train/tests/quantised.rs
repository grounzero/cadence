// SPDX-License-Identifier: GPL-3.0-or-later

//! The loss of a quantised checkpoint, from the engine's own evaluation, must match the trainer's.
//! A net read with its two output perspectives swapped must fail.

use std::collections::BTreeSet;

use cadence_core::chess960::dfrc_fen;
use cadence_core::generate_legal;
use cadence_core::position::Board;
use cadence_core::random::Rng;
use cadence_nnue::net::{EMBEDDED, HEADER_LEN, PAYLOAD_LEN};
use cadence_nnue::{
    AccumulatorStack, AnyNetwork, HIDDEN, Inputs, Network, Provenance, WIDE, WIDER, output_bucket,
};
use cadence_train::checkpoint::check_all;
use cadence_train::export::{CONVERTED, FILL, PADDING, export};
use cadence_train::validate::{Example, quantised_check};

const SCALE: f32 = 400.0;

/// Each position is labelled with the net's own score, so that a net read as it was trained has a
/// loss of zero once the result is left out.
fn labelled<const H: usize>(net: &Network<H>) -> Vec<Example> {
    let mut rng = Rng::new(17);
    let mut out = Vec::new();
    while out.len() < 200 {
        let mut board = Board::from_fen(&dfrc_fen(518, 518)).expect("the start");
        for _ in 0..2 * (1 + rng.below(20)) {
            let legal = generate_legal(&board);
            let Some(&m) = legal.as_slice().get(rng.below(legal.len().max(1))) else {
                break;
            };
            board.play(m);
        }
        let fen = board.to_fen(cadence_core::FenStyle::XFen);
        if !fen.contains(" w ") {
            continue;
        }
        let placement = fen.split(' ').next().expect("a placement");
        let stack = AccumulatorStack::new(net, &board);
        let bucket = output_bucket(board.occupied().count());
        let cp = net.evaluate(stack.current(), board.side_to_move(), bucket);
        let score = i16::try_from(cp).expect("a score inside i16");
        out.push(Example {
            fen: format!("{placement} w - - 0 1"),
            score,
            result: 1,
        });
    }
    out
}

/// What an export would give if it took the two perspectives in the other order.
fn swapped(payload: &[u8]) -> Vec<u8> {
    let mut out = payload.to_vec();
    let first = 2 * (PAYLOAD_LEN / 2 - 2 * HIDDEN - 1);
    let half = 2 * HIDDEN;
    out[first..first + 2 * half].rotate_left(half);
    out
}

#[test]
fn a_net_read_as_trained_passes_the_bar() {
    let net = Network::seeded(5, Provenance::SelfPlay);
    let examples = labelled(&net);
    let payload = net.to_bytes()[HEADER_LEN..].to_vec();
    let loss = quantised_check(&payload, Inputs::Plain, &examples, 0.0, SCALE, 0.0)
        .expect("inside the bar");
    assert!(loss < 1e-6, "{loss}");
}

#[test]
fn an_export_read_with_its_perspectives_swapped_fails_the_bar() {
    let net = Network::seeded(5, Provenance::SelfPlay);
    let examples = labelled(&net);
    let misread = swapped(&net.to_bytes()[HEADER_LEN..]);
    let refused = quantised_check(&misread, Inputs::Plain, &examples, 0.0, SCALE, 0.0);
    let error = refused.expect_err("a misread export passed the bar");
    assert!(error.contains("outside"), "{error}");
}

#[test]
fn a_wide_net_read_as_trained_passes_the_bar() {
    let net = Network::<WIDE>::generate(5, Provenance::SelfPlay);
    let examples = labelled(&net);
    let payload = net.to_bytes()[HEADER_LEN..].to_vec();
    let loss = quantised_check(&payload, Inputs::Plain, &examples, 0.0, SCALE, 0.0)
        .expect("inside the bar");
    assert!(loss < 1e-6, "{loss}");
}

#[test]
fn a_third_width_net_read_as_trained_passes_the_bar() {
    let net = Network::<WIDER>::generate(5, Provenance::SelfPlay);
    let examples = labelled(&net);
    let payload = net.to_bytes()[HEADER_LEN..].to_vec();
    let loss = quantised_check(&payload, Inputs::Plain, &examples, 0.0, SCALE, 0.0)
        .expect("inside the bar");
    assert!(loss < 1e-6, "{loss}");
}

fn read_scored_and_exported<const H: usize>(net: &Network<H>) {
    let layout = net.layout();
    let examples = labelled(net);
    let payload = net.to_bytes()[HEADER_LEN..].to_vec();
    let loss = quantised_check(&payload, layout, &examples, 0.0, SCALE, 0.0);
    assert!(loss.as_ref().is_ok_and(|&l| l < 1e-6), "{loss:?}");

    let mut saved = payload.clone();
    let padding = payload.len().next_multiple_of(PADDING) - payload.len();
    saved.extend(FILL.iter().cycle().take(padding));
    let run = std::env::temp_dir().join(format!("cadence-in-play-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&run);
    let checkpoint = run.join("net-10");
    std::fs::create_dir_all(&checkpoint).expect("a checkpoint directory");
    std::fs::write(checkpoint.join("quantised.bin"), &saved).expect("writes");
    let checked = check_all(&run, "net", H, layout, &[checkpoint], &mut BTreeSet::new());
    let _ = std::fs::remove_dir_all(&run);
    assert_eq!(checked, Ok(1));

    let trainer = "0".repeat(40);
    let manifest = CONVERTED.as_bytes();
    let net = export(&saved, layout, Provenance::SelfPlay, &trainer, manifest);
    let file = net.expect("exports").to_bytes();
    assert_eq!(&file[HEADER_LEN..], payload);
    let back = AnyNetwork::for_datagen(&file).expect("the engine loads it");
    assert_eq!((back.hidden(), back.outputs()), (H, layout.outputs));
}

#[test]
fn the_net_the_engine_plays_with_is_read_scored_and_exported_at_its_shape() {
    let net = AnyNetwork::shipped(EMBEDDED).expect("an embedded net");
    match net.expect("it loads") {
        AnyNetwork::Narrow(net) => read_scored_and_exported(&net),
        AnyNetwork::Wide(net) => read_scored_and_exported(&net),
        AnyNetwork::Wider(net) => read_scored_and_exported(&net),
    }
}

/// The header names mirrored inputs, although the weights are a plain net's.
fn mirrored() -> (Vec<u8>, Network) {
    let payload = Network::seeded(5, Provenance::SelfPlay).to_bytes()[HEADER_LEN..].to_vec();
    let net = Network::<HIDDEN>::load_payload_as(
        &payload,
        Inputs::Mirrored,
        Provenance::SelfPlay,
        &"0".repeat(40),
        [0; 32],
    )
    .expect("loads");
    (payload, net)
}

/// Weights read under the wrong layout must fail, whichever of the two layouts they were trained
/// with. No other test here scores a net whose header names mirrored inputs.
#[test]
fn a_net_is_scored_under_the_layout_it_was_trained_with() {
    let (payload, net) = mirrored();
    let examples = labelled(&net);
    let loss = quantised_check(&payload, Inputs::Mirrored, &examples, 0.0, SCALE, 0.0)
        .expect("inside the bar");
    assert!(loss < 1e-9, "{loss}");
    let as_plain = quantised_check(&payload, Inputs::Plain, &examples, 0.0, SCALE, 0.0);
    assert!(
        as_plain.as_ref().is_err_and(|e| e.contains("outside")),
        "{as_plain:?}"
    );
    let plain = Network::seeded(5, Provenance::SelfPlay);
    let as_mirrored = quantised_check(
        &payload,
        Inputs::Mirrored,
        &labelled(&plain),
        0.0,
        SCALE,
        0.0,
    );
    assert!(
        as_mirrored.as_ref().is_err_and(|e| e.contains("outside")),
        "{as_mirrored:?}"
    );
}
