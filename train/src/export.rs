// SPDX-License-Identifier: GPL-3.0-or-later

//! A quantised checkpoint to the engine's file: the weights as the trainer saved them, already the
//! engine's order, behind a header naming the provenance, the recipe's commit and the data.

use core::fmt;

use cadence_core::features::NUM_INPUTS;
use cadence_dataset::sha256::sha256;
use cadence_nnue::net::{QA, QB};
use cadence_nnue::{
    AnyNetwork, HIDDEN, Inputs, Layout, LoadError, Network, Outputs, Provenance, WIDE, WIDER,
};

/// The trainer pads every quantised file to a multiple of this many bytes.
pub const PADDING: usize = 64;

/// The clip on the output weights from 512 lanes up, which quantises to 64, the most at which 512
/// of them at the activation's ceiling keep their sum inside `i32`. A wider net is summed in
/// blocks of that many lanes, each bounded alone, so the same clip serves it.
pub const WIDE_OUTPUT_CLIP: f32 = 1.0;

/// The clip the recipe sets on the output weights at `hidden`, `None` where the optimiser's own
/// 1.98 already keeps the sum inside the loader's bound.
#[must_use]
pub fn output_clip(hidden: usize) -> Option<f32> {
    (hidden >= WIDE).then_some(WIDE_OUTPUT_CLIP)
}

/// The widths the engine reads, widest first.
pub const WIDTHS: [usize; 3] = [WIDER, WIDE, HIDDEN];

/// The widest width whose weights `len` bytes hold under `layout`, padded after or not.
#[must_use]
pub fn width_within(len: usize, layout: impl Into<Layout>) -> Option<usize> {
    let layout = layout.into();
    WIDTHS.into_iter().find(|&h| len >= layout.payload_len(h))
}

/// The clip on a bucketed net's first-layer weights and on the columns its buckets share. A saved
/// weight is the sum of the two, so it stays inside the 1.98 the optimiser holds any weight to.
pub const BUCKETED_INPUT_CLIP: f32 = 0.99;

/// The hidden width a padded quantised checkpoint of this length holds under `layout`, if it is
/// one the engine reads.
#[must_use]
pub fn width_of(quantised_len: usize, layout: impl Into<Layout>) -> Option<usize> {
    let layout = layout.into();
    WIDTHS
        .into_iter()
        .find(|&h| layout.payload_len(h).next_multiple_of(PADDING) == quantised_len)
}

/// The file beside a bucketed checkpoint's `raw.bin` holding its weights with the shared columns
/// added into each bucket, the unquantised form of what its quantised file holds.
pub const FOLDED: &str = "folded.bin";

/// What the pinned trainer pads with, repeated from the first byte after the weights.
pub const FILL: &[u8; 6] = b"bullet";

/// The first line of every manifest the converter writes, which a self-play net's data must have.
pub const CONVERTED: &str = "# cadence conversion manifest, written by cadence-tools convert\n";

#[derive(Debug, PartialEq, Eq)]
pub enum ExportError {
    Length {
        want: usize,
        got: usize,
    },
    Padding,
    /// A self-play or canary claim for data whose manifest the converter did not write.
    NotConverted,
    /// Unquantised weights of another length than the checkpoint's width has.
    RawLength {
        want: usize,
        got: usize,
    },
    /// Unquantised output weights that do not quantise to the checkpoint's own, so are not its.
    RawDisagrees {
        word: usize,
    },
    /// A scaled output weight or bias past what its 16 bits hold.
    Scaled {
        word: usize,
    },
    /// Shared columns of another length than one bucket's rows at the checkpoint's width.
    SharedLength {
        want: usize,
        got: usize,
    },
    /// A first-layer weight that, with its shared column added, quantises to another value than
    /// the checkpoint holds.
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

/// The checkpoint with its output weights and biases replaced by the unquantised ones times
/// `factor`, quantised once as the trainer quantises them; the first layer's words are left alone.
///
/// # Errors
///
/// A checkpoint of neither width under `layout`, unquantised weights of another length or that do
/// not quantise to the checkpoint's own output layers, or a scaled word past 16 bits.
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
        // The biases follow every layer's weights and are saved at both scales, the weights at the
        // output's alone.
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

/// A bucketed checkpoint's unquantised weights with the columns its buckets share added into each
/// bucket's rows, as its quantised file holds them, and its output layers in the engine's order.
///
/// # Errors
///
/// A checkpoint of neither width, unquantised weights or shared columns of another length, or a
/// summed first-layer weight that does not quantise to the checkpoint's own.
pub fn fold_shared(quantised: &[u8], raw: &[u8], shared: &[f32]) -> Result<Vec<u8>, ExportError> {
    fold_shared_with(quantised, raw, shared, Outputs::One)
}

/// `fold_shared` for a checkpoint of `outputs` output layers.
///
/// # Errors
///
/// As `fold_shared`.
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
        // Summed in 32 bits and quantised in 64, as the trainer saves the quantised file.
        let sum = f32::from_le_bytes(float) + shared[word % block];
        let held = i16::from_le_bytes([quantised[2 * word], quantised[2 * word + 1]]);
        if (f64::from(QA) * f64::from(sum)).round() as i64 != i64::from(held) {
            return Err(ExportError::SharedDisagrees { word });
        }
        folded[4 * word..4 * word + 4].copy_from_slice(&sum.to_le_bytes());
    }
    // The output layers are written as the engine reads them, each layer's weights together.
    let first = inputs.rows() * hidden + hidden;
    let count = outputs.count();
    for word in 0..count * (2 * hidden + 1) {
        let (at, from) = (first + word, first + raw_output_word(word, hidden, count));
        folded[4 * at..4 * at + 4].copy_from_slice(&raw[4 * from..4 * from + 4]);
    }
    Ok(folded)
}

/// Where the trainer's unquantised file holds output word `word` of a net of `count` layers, counted
/// from the first output word: that file keeps each input's weights to every layer together, and
/// the biases follow them in either order.
fn raw_output_word(word: usize, hidden: usize, count: usize) -> usize {
    let weights = count * 2 * hidden;
    if word >= weights {
        return word;
    }
    (word % (2 * hidden)) * count + word / (2 * hidden)
}

/// The hidden width of a padded quantised checkpoint under `layout`.
///
/// # Errors
///
/// A length neither width has.
fn checkpoint_width(quantised: &[u8], layout: Layout) -> Result<usize, ExportError> {
    width_of(quantised.len(), layout).ok_or_else(|| ExportError::Length {
        want: layout.payload_len(HIDDEN).next_multiple_of(PADDING),
        got: quantised.len(),
    })
}

/// As [`checkpoint_width`], for a checkpoint read beside its unquantised weights.
///
/// # Errors
///
/// A checkpoint of neither width, or unquantised weights of another length than its width has.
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

/// The result is what the engine loads, at the width the checkpoint's length names under `layout`,
/// refused by the same checks as a file.
///
/// # Errors
///
/// A checkpoint of neither width's length or with padding that is not the trainer's fill, a
/// self-play or canary claim for data the converter did not write, or anything the loader refuses.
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
