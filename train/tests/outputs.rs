// SPDX-License-Identifier: GPL-3.0-or-later

//! A checkpoint of output layers by pieces, exported and folded: the trainer saves each layer's
//! quantised weights together but keeps its unquantised file input by input, and both read alike.

use cadence_core::features::NUM_INPUTS;
use cadence_nnue::net::{HEADER_LEN, QA, QB};
use cadence_nnue::{HIDDEN, Inputs, Layout, Network, OUTPUT_BUCKETS, Outputs, Provenance};
use cadence_train::export::{
    CONVERTED, ExportError, FILL, PADDING, export, fold, fold_shared_with,
};

const TRAINER: &str = "0123456789abcdef0123456789abcdef01234567";

const PIECES: Layout = Layout {
    inputs: Inputs::Bucketed,
    outputs: Outputs::ByPieces,
};

/// The first output word, after the first layer and its biases.
const FIRST: usize = Inputs::Bucketed.rows() * HIDDEN + HIDDEN;

/// Every layer's weights for both perspectives, before the layers' biases.
const WEIGHTS: usize = OUTPUT_BUCKETS * 2 * HIDDEN;

fn manifest() -> Vec<u8> {
    format!("{CONVERTED}converter-commit\t{TRAINER}\n").into_bytes()
}

/// A seeded net of eight layers in the order the trainer saves it quantised, padded as it pads.
fn checkpoint() -> Vec<u8> {
    let net = Network::<HIDDEN>::generate_shaped(3, PIECES, Provenance::SelfPlay);
    let mut bytes = net.to_bytes()[HEADER_LEN..].to_vec();
    let payload = bytes.len();
    for i in 0..payload.next_multiple_of(PADDING) - payload {
        bytes.push(FILL[i % FILL.len()]);
    }
    bytes
}

/// Each word of the checkpoint over the scale it was saved at, in the engine's order.
fn floats(saved: &[u8]) -> Vec<f32> {
    let scale = |q: i32| f32::from(i16::try_from(q).expect("a scale fits 16 bits"));
    (0..PIECES.payload_len(HIDDEN) / 2)
        .map(|i| {
            let word = f32::from(i16::from_le_bytes([saved[2 * i], saved[2 * i + 1]]));
            let q = if i < FIRST {
                QA
            } else if i < FIRST + WEIGHTS {
                QB
            } else {
                QA * QB
            };
            word / scale(q)
        })
        .collect()
}

/// The same words with the output weights in the trainer's own order, each input's weights to
/// every layer together.
fn trainer_order(engine: &[f32]) -> Vec<f32> {
    let mut raw = engine.to_vec();
    for word in 0..WEIGHTS {
        let (layer, input) = (word / (2 * HIDDEN), word % (2 * HIDDEN));
        raw[FIRST + input * OUTPUT_BUCKETS + layer] = engine[FIRST + word];
    }
    raw
}

fn bytes(words: &[f32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// The quantised checkpoint exports as a net of eight layers whose weights arrive unchanged.
#[test]
fn a_checkpoint_of_output_layers_exports_unchanged() {
    let saved = checkpoint();
    let net = export(&saved, PIECES, Provenance::SelfPlay, TRAINER, &manifest());
    let net = net.expect("exports");
    assert_eq!(net.outputs(), Outputs::ByPieces);
    let file = net.to_bytes();
    assert_eq!(&file[HEADER_LEN..], &saved[..PIECES.payload_len(HIDDEN)]);
}

/// A factor of 1 folds the checkpoint to itself and a half halves each output word, reading the
/// unquantised file across the trainer's order. The same words in the engine's order are another
/// checkpoint's to the fold.
#[test]
fn the_fold_reads_each_layer_across_the_trainer_s_order() {
    let saved = checkpoint();
    let engine = floats(&saved);
    let raw = bytes(&trainer_order(&engine));
    let same = fold(&saved, &raw, PIECES, 1.0);
    assert_eq!(same.as_deref(), Ok(saved.as_slice()));
    let half = fold(&saved, &raw, PIECES, 0.5).expect("folds");
    let word = |b: &[u8], i: usize| i16::from_le_bytes([b[2 * i], b[2 * i + 1]]);
    let outputs = &engine[FIRST..FIRST + WEIGHTS + OUTPUT_BUCKETS];
    for (at, &float) in outputs.iter().enumerate() {
        // Halved from the unquantised word as the fold reads it, which a half rounds either way.
        let q = if at < WEIGHTS { QB } else { QA * QB };
        let want = (f64::from(q) * f64::from(float) * 0.5).round() as i16;
        assert_eq!(word(&half, FIRST + at), want, "output word {at}");
    }
    let misread = fold(&saved, &bytes(&engine), PIECES, 1.0);
    assert!(
        matches!(misread, Err(ExportError::RawDisagrees { .. })),
        "{misread:?}"
    );
}

/// The folded file a forward check reads holds the output layers in the engine's order, from the
/// trainer's own, with the first layer's shared columns added in.
#[test]
fn the_folded_file_holds_the_layers_in_the_engine_s_order() {
    let saved = checkpoint();
    let engine = floats(&saved);
    let raw = bytes(&trainer_order(&engine));
    let shared = vec![0.0; NUM_INPUTS * HIDDEN];
    let folded = fold_shared_with(&saved, &raw, &shared, Outputs::ByPieces);
    assert_eq!(folded, Ok(bytes(&engine)));
}
