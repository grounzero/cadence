// SPDX-License-Identifier: GPL-3.0-or-later

//! Turns a quantised checkpoint into the engine's net file by adding a header that names where the
//! net came from, the commit that trained it and its data. The weights are already in the engine's
//! order, and `fold` changes the output layers only when an export scales them.

use core::fmt;

use cadence_core::features::NUM_INPUTS;
use cadence_dataset::sha256::sha256;
use cadence_nnue::net::{QA, QB};
use cadence_nnue::{
    AnyNetwork, HIDDEN, Inputs, Layout, LoadError, Network, Outputs, Provenance, WIDE, WIDER,
};

/// The trainer pads every quantised file to a multiple of this many bytes.
pub const PADDING: usize = 64;

/// The limit on each output weight of a net with 512 lanes or more. It quantises to 64, the most at
/// which 512 lanes at their highest cannot overflow an `i32`, and a wider net is summed in blocks
/// of 512 lanes.
pub const WIDE_OUTPUT_CLIP: f32 = 1.0;

/// `None` means that the optimiser's own limit of 1.98 already keeps the sum within the loader's
/// bound.
#[must_use]
pub fn output_clip(hidden: usize) -> Option<f32> {
    (hidden >= WIDE).then_some(WIDE_OUTPUT_CLIP)
}

/// Must run from widest to narrowest, because `width_within` takes the first that fits.
pub const WIDTHS: [usize; 3] = [WIDER, WIDE, HIDDEN];

/// Returns the widest net that `len` bytes can hold, with or without the trainer's padding.
#[must_use]
pub fn width_within(len: usize, layout: impl Into<Layout>) -> Option<usize> {
    let layout = layout.into();
    WIDTHS.into_iter().find(|&h| len >= layout.payload_len(h))
}

/// The limit on a bucketed net's first-layer weights, and on the columns its buckets share. A saved
/// weight is the sum of one of each, so it stays within the 1.98 the optimiser allows any weight.
pub const BUCKETED_INPUT_CLIP: f32 = 0.99;

/// `quantised_len` must include the trainer's padding.
#[must_use]
pub fn width_of(quantised_len: usize, layout: impl Into<Layout>) -> Option<usize> {
    let layout = layout.into();
    WIDTHS
        .into_iter()
        .find(|&h| layout.payload_len(h).next_multiple_of(PADDING) == quantised_len)
}

/// A file beside a bucketed checkpoint's `raw.bin` with the shared columns added to each bucket. It
/// holds the same weights as the quantised file, but unrounded.
pub const FOLDED: &str = "folded.bin";

/// What the pinned trainer pads with, starting from its first letter right after the weights.
pub const FILL: &[u8; 6] = b"bullet";

/// The first line of every manifest the converter writes, so it must match the converter's own
/// text. A self-play net's data must have it.
pub const CONVERTED: &str = "# cadence conversion manifest, written by cadence-tools convert\n";

#[derive(Debug, PartialEq, Eq)]
pub enum ExportError {
    Length {
        want: usize,
        got: usize,
    },
    Padding,
    /// A net claimed as self-play or canary whose data did not come from the converter.
    NotConverted,
    /// Unquantised weights of the wrong length for the checkpoint's width.
    RawLength {
        want: usize,
        got: usize,
    },
    /// Unquantised output weights that do not round to the checkpoint's own, so they belong to
    /// another checkpoint.
    RawDisagrees {
        word: usize,
    },
    /// A scaled output weight or bias too large for 16 bits.
    Scaled {
        word: usize,
    },
    /// Shared columns that are not as long as one bucket's rows at the checkpoint's width.
    SharedLength {
        want: usize,
        got: usize,
    },
    /// A first-layer weight that, with its shared column added, does not round to the checkpoint's
    /// own.
    SharedDisagrees {
        word: usize,
    },
    Load(LoadError),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExportError::Length { want, got } => {
                write!(
                    f,
                    "{got} bytes where a padded checkpoint of this shape is {want}"
                )
            }
            ExportError::Padding => {
                write!(f, "the padding after the weights is not the trainer's fill")
            }
            ExportError::NotConverted => write!(
                f,
                "a self-play or canary net needs a manifest cadence-tools convert wrote"
            ),
            ExportError::RawLength { want, got } => {
                write!(
                    f,
                    "{got} bytes of unquantised weights where this width has {want}"
                )
            }
            ExportError::RawDisagrees { word } => write!(
                f,
                "the unquantised weights are not this checkpoint's: output word {word} quantises \
                 to another value than the checkpoint holds"
            ),
            ExportError::Scaled { word } => {
                write!(
                    f,
                    "output word {word} times the factor does not fit 16 bits"
                )
            }
            ExportError::SharedLength { want, got } => {
                write!(
                    f,
                    "{got} shared weights where one bucket's rows hold {want}"
                )
            }
            ExportError::SharedDisagrees { word } => write!(
                f,
                "the shared columns are not this checkpoint's: first-layer word {word}, with its \
                 shared column added, quantises to another value than the checkpoint holds"
            ),
            ExportError::Load(e) => write!(f, "the engine's loader refuses it: {e}"),
        }
    }
}

/// Replaces the output layers with the unquantised ones times `factor`, so that they are rounded
/// only once. The first layer is left alone.
///
/// # Errors
///
/// Fails if the checkpoint has no width the engine reads, the unquantised weights have the wrong
/// length or do not round to the checkpoint's own, or a scaled value does not fit in 16 bits.
pub fn fold(
    quantised: &[u8],
    raw: &[u8],
    layout: impl Into<Layout>,
    factor: f32,
) -> Result<Vec<u8>, ExportError> {
    let layout = layout.into();
    let hidden = unquantised_width(quantised, raw, layout)?;
    let first = layout.inputs.rows() * hidden + hidden;
    let count = layout.outputs.count();
    let weights = count * 2 * hidden;
    let mut folded = quantised.to_vec();
    for word in 0..weights + count {
        let at = first + word;
        let from = first + raw_output_word(word, hidden, count);
        let mut float = [0; 4];
        float.copy_from_slice(&raw[4 * from..4 * from + 4]);
        // The biases come after every layer's weights. They are stored at both scales multiplied,
        // and the weights at `QB` alone.
        let scale = if word >= weights { QA * QB } else { QB };
        let unit = f64::from(scale) * f64::from(f32::from_le_bytes(float));
        let held = i16::from_le_bytes([quantised[2 * at], quantised[2 * at + 1]]);
        if unit.round() as i64 != i64::from(held) {
            return Err(ExportError::RawDisagrees { word });
        }
        let scaled = (unit * f64::from(factor)).round();
        if scaled.abs() > f64::from(i16::MAX) {
            return Err(ExportError::Scaled { word });
        }
        folded[2 * at..2 * at + 2].copy_from_slice(&(scaled as i16).to_le_bytes());
    }
    Ok(folded)
}

/// Returns a bucketed checkpoint's unquantised weights with the shared columns added to each
/// bucket, and the output layers in the engine's order.
///
/// # Errors
///
/// Fails if the checkpoint has no width the engine reads, the unquantised weights or the shared
/// columns have the wrong length, or a first-layer sum does not round to the checkpoint's own.
pub fn fold_shared(quantised: &[u8], raw: &[u8], shared: &[f32]) -> Result<Vec<u8>, ExportError> {
    fold_shared_with(quantised, raw, shared, Outputs::One)
}

/// As `fold_shared`, for a checkpoint with `outputs` output layers.
///
/// # Errors
///
/// Fails as `fold_shared` does.
pub fn fold_shared_with(
    quantised: &[u8],
    raw: &[u8],
    shared: &[f32],
    outputs: Outputs,
) -> Result<Vec<u8>, ExportError> {
    let inputs = Inputs::Bucketed;
    let layout = Layout { inputs, outputs };
    let hidden = unquantised_width(quantised, raw, layout)?;
    let block = NUM_INPUTS * hidden;
    if shared.len() != block {
        return Err(ExportError::SharedLength {
            want: block,
            got: shared.len(),
        });
    }
    let mut folded = raw.to_vec();
    for word in 0..inputs.rows() * hidden {
        let mut float = [0; 4];
        float.copy_from_slice(&raw[4 * word..4 * word + 4]);
        // Added in 32 bits and rounded in 64, exactly as the trainer does it, or a weight could
        // round to another value.
        let sum = f32::from_le_bytes(float) + shared[word % block];
        let held = i16::from_le_bytes([quantised[2 * word], quantised[2 * word + 1]]);
        if (f64::from(QA) * f64::from(sum)).round() as i64 != i64::from(held) {
            return Err(ExportError::SharedDisagrees { word });
        }
        folded[4 * word..4 * word + 4].copy_from_slice(&sum.to_le_bytes());
    }
    // The engine wants each output layer's weights together, but the trainer's file keeps each
    // input's together.
    let first = inputs.rows() * hidden + hidden;
    let count = outputs.count();
    for word in 0..count * (2 * hidden + 1) {
        let (at, from) = (first + word, first + raw_output_word(word, hidden, count));
        folded[4 * at..4 * at + 4].copy_from_slice(&raw[4 * from..4 * from + 4]);
    }
    Ok(folded)
}

/// Returns where the trainer's unquantised file holds output word `word`, both counted from the
/// first output word. That file keeps each input's weights to every layer together, and the biases
/// come last in either order.
fn raw_output_word(word: usize, hidden: usize, count: usize) -> usize {
    let weights = count * 2 * hidden;
    if word >= weights {
        return word;
    }
    (word % (2 * hidden)) * count + word / (2 * hidden)
}

/// # Errors
///
/// Fails on a length that no width has.
fn checkpoint_width(quantised: &[u8], layout: Layout) -> Result<usize, ExportError> {
    width_of(quantised.len(), layout).ok_or_else(|| ExportError::Length {
        want: layout.payload_len(HIDDEN).next_multiple_of(PADDING),
        got: quantised.len(),
    })
}

/// Also checks that the unquantised weights are of the same width.
///
/// # Errors
///
/// Fails if the checkpoint has no width the engine reads, or the unquantised weights have the wrong
/// length for it.
fn unquantised_width(quantised: &[u8], raw: &[u8], layout: Layout) -> Result<usize, ExportError> {
    let hidden = checkpoint_width(quantised, layout)?;
    let want = layout.payload_len(hidden) * 2;
    if raw.len() != want {
        return Err(ExportError::RawLength {
            want,
            got: raw.len(),
        });
    }
    Ok(hidden)
}

/// The engine's own loader checks the net here, so a file it would refuse is never written.
///
/// # Errors
///
/// Fails if the checkpoint's length or padding is wrong, a self-play or canary net's data did not
/// come from the converter, or the loader refuses the net.
pub fn export(
    quantised: &[u8],
    layout: impl Into<Layout>,
    provenance: Provenance,
    trainer: &str,
    manifest: &[u8],
) -> Result<AnyNetwork, ExportError> {
    let layout = layout.into();
    let hidden = checkpoint_width(quantised, layout)?;
    let (payload, pad) = quantised.split_at(layout.payload_len(hidden));
    if pad.iter().zip(FILL.iter().cycle()).any(|(b, f)| b != f) {
        return Err(ExportError::Padding);
    }
    let self_play_data = matches!(provenance, Provenance::SelfPlay | Provenance::Canary);
    if self_play_data && !manifest.starts_with(CONVERTED.as_bytes()) {
        return Err(ExportError::NotConverted);
    }
    let manifest = sha256(manifest);
    let net = match hidden {
        WIDER => {
            Network::<WIDER>::load_payload_shaped(payload, layout, provenance, trainer, manifest)
                .map(AnyNetwork::from)
        }
        WIDE => {
            Network::<WIDE>::load_payload_shaped(payload, layout, provenance, trainer, manifest)
                .map(AnyNetwork::from)
        }
        _ => Network::<HIDDEN>::load_payload_shaped(payload, layout, provenance, trainer, manifest)
            .map(AnyNetwork::from),
    };
    net.map_err(ExportError::Load)
}
