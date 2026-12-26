// SPDX-License-Identifier: GPL-3.0-or-later

//! The network file: a header that names the format, the network's shape, its trainer and where its
//! training data came from, then the weights. A file whose weights could overflow the evaluation's
//! arithmetic is refused when it loads, so nothing later has to check.

use cadence_core::features::{KING_BUCKETS, NUM_INPUTS};

mod any;
mod error;
mod header;

pub use any::AnyNetwork;
pub use error::LoadError;
use header::{INPUTS_AT, OUTPUTS_AT, Origin, read_header, write_header};
pub use header::{LEELA_MIX, Provenance};

/// The narrowest width a net may have, in sums kept for each side's view of the board (its
/// perspective). The types here default to it, and the shipped net may be wider, so a caller that
/// loads that net needs `AnyNetwork`.
pub const HIDDEN: usize = 256;
pub const WIDE: usize = 512;
pub const WIDER: usize = 768;
/// How many of a perspective's sums the output layer adds up in 32 bits. More at once could
/// overflow, so a wider net is added up in blocks of this size, and the blocks' totals in 64 bits.
pub const OUTPUT_BLOCK: usize = 512;
/// The scale of the first layer's weights, where a trained 1.0 is stored as this, and so also the
/// activation's ceiling.
pub const QA: i32 = 255;
/// The scale of the output layer's weights, where a trained 1.0 is stored as this.
pub const QB: i32 = 64;
/// How many centipawns a trained output of 1.0 is worth.
pub const SCALE: i32 = 400;
pub const OUTPUT_BUCKETS: usize = 8;

pub const HEADER_LEN: usize = 128;
/// For plain inputs and one output layer only; `Layout::payload_len` covers every net.
#[must_use]
pub const fn payload_len(hidden: usize) -> usize {
    Inputs::Plain.payload_len(hidden)
}
pub const PAYLOAD_LEN: usize = payload_len(HIDDEN);

/// The net this build ships, compiled in from the file. An empty file means the build ships no net
/// and scores positions with the handcrafted evaluation.
pub const EMBEDDED: &[u8] = include_bytes!("../net.cdnn");

/// A board holds at most 32 pieces, so no sum ever includes more feature weights than this.
const MAX_ACTIVE: usize = 32;
/// Every net is stored with as many rows as the largest layout has, so that an update indexes an
/// array whose length the compiler knows. A smaller layout fills the first rows and leaves the rest
/// zero.
const ROWS: usize = KING_BUCKETS * NUM_INPUTS;

/// How a piece on a square picks its first-layer row, which must match how the net was trained.
/// `Mirrored` flips the board left to right while the perspective's own king is on files e to h,
/// and `Bucketed` does so too and has a separate block of rows for each group of king squares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inputs {
    Plain,
    Mirrored,
    Bucketed,
}

impl Inputs {
    #[must_use]
    pub const fn rows(self) -> usize {
        match self {
            Inputs::Plain | Inputs::Mirrored => NUM_INPUTS,
            Inputs::Bucketed => KING_BUCKETS * NUM_INPUTS,
        }
    }

    /// For a net of one output layer.
    #[must_use]
    pub const fn payload_len(self, hidden: usize) -> usize {
        self.payload_len_with(Outputs::One, hidden)
    }

    /// Two bytes for each number in the file: the first layer's weights and biases, then every
    /// output layer's weights for both perspectives, then the output biases.
    #[must_use]
    pub const fn payload_len_with(self, outputs: Outputs, hidden: usize) -> usize {
        2 * (self.rows() * hidden + hidden + outputs.count() * (2 * hidden + 1))
    }

    const fn byte(self) -> u8 {
        match self {
            Inputs::Plain => 0,
            Inputs::Mirrored => 1,
            Inputs::Bucketed => 2,
        }
    }

    const fn named(byte: u8) -> Option<Inputs> {
        match byte {
            0 => Some(Inputs::Plain),
            1 => Some(Inputs::Mirrored),
            2 => Some(Inputs::Bucketed),
            _ => None,
        }
    }

    /// An unknown byte counts as plain, so that the length and the row count can be checked before
    /// `read_header` refuses the byte itself.
    fn implied(byte: u8) -> Inputs {
        Inputs::named(byte).unwrap_or(Inputs::Plain)
    }
}

/// Which output layer scores a position: always the same one, or the one `output_bucket` picks from
/// the number of pieces on the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outputs {
    One,
    ByPieces,
}

impl Outputs {
    #[must_use]
    pub const fn count(self) -> usize {
        match self {
            Outputs::One => 1,
            Outputs::ByPieces => OUTPUT_BUCKETS,
        }
    }

    const fn byte(self) -> u8 {
        match self {
            Outputs::One => 0,
            Outputs::ByPieces => 8,
        }
    }

    const fn named(byte: u8) -> Option<Outputs> {
        match byte {
            0 => Some(Outputs::One),
            8 => Some(Outputs::ByPieces),
            _ => None,
        }
    }

    /// An unknown byte counts as one layer, so that the length can be checked before `read_header`
    /// refuses the byte itself.
    fn implied(byte: u8) -> Outputs {
        Outputs::named(byte).unwrap_or(Outputs::One)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub inputs: Inputs,
    pub outputs: Outputs,
}

impl Layout {
    #[must_use]
    pub const fn payload_len(self, hidden: usize) -> usize {
        self.inputs.payload_len_with(self.outputs, hidden)
    }
}

impl From<Inputs> for Layout {
    fn from(inputs: Inputs) -> Layout {
        Layout {
            inputs,
            outputs: Outputs::One,
        }
    }
}

/// Each bucket covers four piece counts, starting from two, and the last takes everything from 30
/// up. The trainer picks a position's output layer from its piece count in the same way, and the
/// two must agree, or a position is scored by a layer that was trained on others.
#[must_use]
pub fn output_bucket(pieces: u32) -> usize {
    let band = usize::try_from(pieces.saturating_sub(2) / 4).unwrap_or(usize::MAX);
    band.min(OUTPUT_BUCKETS - 1)
}

/// A row of `H` weights that starts on a cache line. Left to the allocator, rows usually start part
/// way into one, and then every other wide read has to fetch two lines.
#[derive(Clone, Copy)]
#[repr(C, align(64))]
pub(crate) struct Row<const H: usize>(pub(crate) [i16; H]);

const _: () = assert!(align_of::<Row<HIDDEN>>() == 64);
// A row must fill its lines, or there would be gaps between the rows.
const _: () = assert!(size_of::<Row<HIDDEN>>() == 2 * HIDDEN);
const _: () = assert!(size_of::<Row<WIDE>>() == 2 * WIDE);
const _: () = assert!(size_of::<Row<WIDER>>() == 2 * WIDER);

/// The weights in the order the trainer writes them: a row of `H` for each input feature, and in a
/// bucketed net one whole block of rows for each king bucket in turn.
pub struct Network<const H: usize = HIDDEN> {
    pub(crate) weights: Box<[Row<H>; ROWS]>,
    pub(crate) bias: [i16; H],
    /// Within a layer the side to move's weights come first and then the other side's, as the
    /// trainer writes them. A net with one output layer holds a copy of it in every place, so that
    /// `evaluate` can index by bucket without asking.
    pub(crate) output: Box<[[Row<H>; 2]; OUTPUT_BUCKETS]>,
    pub(crate) output_bias: [i16; OUTPUT_BUCKETS],
    origin: Origin,
}

/// These use the default width, so that a caller that never names one gets `HIDDEN`. `AnyNetwork`
/// loads a net of any width.
impl Network {
    /// # Errors
    ///
    /// A file of the wrong length or header, or weights that could overflow, as `LoadError` says.
    pub fn from_bytes(bytes: &[u8]) -> Result<Network, LoadError> {
        Network::load(bytes)
    }

    /// Takes a trainer's weights in file order and puts them through every check a file gets.
    ///
    /// # Errors
    ///
    /// As `from_bytes`, or a trainer commit or provenance that the header cannot hold.
    pub fn from_payload(
        payload: &[u8],
        provenance: Provenance,
        trainer: &str,
        manifest: [u8; 32],
    ) -> Result<Network, LoadError> {
        Network::load_payload(payload, provenance, trainer, manifest)
    }

    /// As `from_bytes`, but refuses every net whose provenance is not self-play, because no other
    /// may generate training data.
    ///
    /// # Errors
    ///
    /// As `from_bytes`, `LoadError::Canary` for a canary net, and `LoadError::NotSelfPlay` for a
    /// net trained on an outside dataset.
    pub fn for_datagen(bytes: &[u8]) -> Result<Network, LoadError> {
        Network::load_for_datagen(bytes)
    }

    /// The net a build ships, for play and the bench: `None` if `bytes` is empty, and refused
    /// unless its provenance is self-play or `LEELA_MIX`. `for_datagen` is stricter and refuses
    /// `LEELA_MIX` too.
    #[must_use]
    pub fn shipped(bytes: &[u8]) -> Option<Result<Network, LoadError>> {
        (!bytes.is_empty()).then(|| Network::load_shipped(bytes))
    }

    /// Random weights, small enough to pass the load check, for tests and timing.
    #[must_use]
    pub fn seeded(seed: u64, provenance: Provenance) -> Network {
        Network::generate(seed, provenance)
    }
}

impl<const H: usize> Network<H> {
    /// As `from_bytes`, for a net of width `H` only. The length is checked before the header, so a
    /// net of another width is refused for its length.
    ///
    /// # Errors
    ///
    /// A file of the wrong length or header, or weights that could overflow, as `LoadError` says.
    pub fn load(bytes: &[u8]) -> Result<Network<H>, LoadError> {
        let layout = bytes.get(INPUTS_AT).copied().unwrap_or(0);
        let outputs = Outputs::implied(bytes.get(OUTPUTS_AT).copied().unwrap_or(0));
        let want = HEADER_LEN + Inputs::implied(layout).payload_len_with(outputs, H);
        let Some((header, _)) = bytes
            .split_first_chunk::<HEADER_LEN>()
            .filter(|_| bytes.len() == want)
        else {
            return Err(LoadError::Length {
                want,
                got: bytes.len(),
            });
        };
        let origin = read_header(header, H)?;
        let mut words = bytes[HEADER_LEN..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&w| i16::from_le_bytes(w));
        let mut next = || words.next().unwrap_or(0);
        let mut weights = zeroed_columns::<H>();
        for row in &mut weights[..origin.inputs.rows()] {
            fill(&mut row.0, &mut next);
        }
        let mut bias = [0; H];
        fill(&mut bias, &mut next);
        let count = origin.outputs.count();
        let mut output = zeroed_outputs::<H>();
        for row in output[..count].as_flattened_mut() {
            fill(&mut row.0, &mut next);
        }
        let mut output_bias = [0; OUTPUT_BUCKETS];
        fill(&mut output_bias[..count], &mut next);
        if count == 1 {
            spread(&mut output, &mut output_bias);
        }
        let net = Network {
            weights,
            bias,
            output,
            output_bias,
            origin,
        };
        net.check()?;
        Ok(net)
    }

    /// `from_payload` at width `H`, for plain inputs and one output layer.
    ///
    /// # Errors
    ///
    /// As `from_payload`.
    pub fn load_payload(
        payload: &[u8],
        provenance: Provenance,
        trainer: &str,
        manifest: [u8; 32],
    ) -> Result<Network<H>, LoadError> {
        Network::load_payload_as(payload, Inputs::Plain, provenance, trainer, manifest)
    }

    /// `load_payload` for weights trained with the layout `inputs`.
    ///
    /// # Errors
    ///
    /// As `from_payload`.
    pub fn load_payload_as(
        payload: &[u8],
        inputs: Inputs,
        provenance: Provenance,
        trainer: &str,
        manifest: [u8; 32],
    ) -> Result<Network<H>, LoadError> {
        Network::load_payload_shaped(payload, inputs.into(), provenance, trainer, manifest)
    }

    /// `load_payload` for weights trained with any layout.
    ///
    /// # Errors
    ///
    /// As `from_payload`.
    pub fn load_payload_shaped(
        payload: &[u8],
        Layout { inputs, outputs }: Layout,
        provenance: Provenance,
        trainer: &str,
        manifest: [u8; 32],
    ) -> Result<Network<H>, LoadError> {
        let trainer: [u8; 40] = trainer
            .as_bytes()
            .try_into()
            .map_err(|_| LoadError::Trainer)?;
        let origin = Origin {
            inputs,
            outputs,
            provenance,
            trainer,
            manifest,
        };
        let mut bytes = write_header(&origin, H).to_vec();
        bytes.extend_from_slice(payload);
        Network::load(&bytes)
    }

    /// # Errors
    ///
    /// As `for_datagen`.
    pub fn load_for_datagen(bytes: &[u8]) -> Result<Network<H>, LoadError> {
        let net = Network::<H>::load(bytes)?;
        match &net.origin.provenance {
            Provenance::SelfPlay => Ok(net),
            Provenance::Canary => Err(LoadError::Canary),
            Provenance::External(name) => Err(LoadError::NotSelfPlay(name.clone())),
        }
    }

    fn load_shipped(bytes: &[u8]) -> Result<Network<H>, LoadError> {
        let net = Network::<H>::load(bytes)?;
        match &net.origin.provenance {
            Provenance::Canary => Err(LoadError::Canary),
            Provenance::External(name) if name != LEELA_MIX => {
                Err(LoadError::NotShipped(name.clone()))
            }
            Provenance::SelfPlay | Provenance::External(_) => Ok(net),
        }
    }

    #[must_use]
    pub fn provenance(&self) -> &Provenance {
        &self.origin.provenance
    }

    #[must_use]
    pub fn inputs(&self) -> Inputs {
        self.origin.inputs
    }

    #[must_use]
    pub fn outputs(&self) -> Outputs {
        self.origin.outputs
    }

    #[must_use]
    pub fn layout(&self) -> Layout {
        Layout {
            inputs: self.origin.inputs,
            outputs: self.origin.outputs,
        }
    }

    /// The commit of the trainer that made this net, as 40 hexadecimal digits.
    #[must_use]
    pub fn trainer(&self) -> String {
        self.origin.trainer.iter().map(|&b| char::from(b)).collect()
    }

    #[must_use]
    pub fn manifest(&self) -> [u8; 32] {
        self.origin.manifest
    }

    /// Must write the words in the order `load` reads them.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let (inputs, outputs) = (self.origin.inputs, self.origin.outputs);
        let mut out = write_header(&self.origin, H).to_vec();
        out.reserve(inputs.payload_len_with(outputs, H));
        let count = outputs.count();
        let words = self.weights[..inputs.rows()]
            .iter()
            .flat_map(|row| &row.0)
            .chain(&self.bias)
            .chain(self.output[..count].iter().flatten().flat_map(|row| &row.0))
            .chain(&self.output_bias[..count]);
        for w in words {
            out.extend_from_slice(&w.to_le_bytes());
        }
        out
    }

    /// Refuses weights that could overflow any sum or product in the evaluation, because builds and
    /// targets could then compute different scores. A lane is bounded within one king bucket's rows
    /// at a time, because a perspective reads all its pieces from one bucket.
    fn check(&self) -> Result<(), LoadError> {
        let mut magnitudes = [0_i64; NUM_INPUTS];
        for lane in 0..H {
            for bucket in self.weights[..self.origin.inputs.rows()]
                .as_chunks::<NUM_INPUTS>()
                .0
            {
                for (m, column) in magnitudes.iter_mut().zip(bucket) {
                    *m = i64::from(column.0[lane]).abs();
                }
                magnitudes.select_nth_unstable_by(MAX_ACTIVE - 1, |a, b| b.cmp(a));
                let largest: i64 = magnitudes[..MAX_ACTIVE].iter().sum();
                let bound = i64::from(self.bias[lane]).abs() + largest;
                if bound > i64::from(i16::MAX) {
                    return Err(LoadError::Lane { lane, bound });
                }
            }
        }
        let layers = self.output[..self.origin.outputs.count()].iter();
        for (perspective, weights) in layers.flatten().enumerate() {
            for (i, &weight) in weights.0.iter().enumerate() {
                if !(-127..=127).contains(&weight) {
                    let index = perspective * H + i;
                    return Err(LoadError::OutputWeight { index, weight });
                }
            }
            // The evaluation adds up each block in `i32`, so each must fit on its own.
            for block in weights.0.chunks(OUTPUT_BLOCK) {
                let magnitudes: i64 = block.iter().map(|&w| i64::from(w).abs()).sum();
                let bound = i64::from(QA * QA) * magnitudes;
                if bound > i64::from(i32::MAX) {
                    return Err(LoadError::OutputSum { bound });
                }
            }
        }
        Ok(())
    }

    /// `seeded` at width `H`. No output weight is above 60 in size, because a full block of weights
    /// all above 64 fails the load check.
    #[must_use]
    pub fn generate(seed: u64, provenance: Provenance) -> Network<H> {
        Network::generate_as(seed, Inputs::Plain, provenance)
    }

    #[must_use]
    pub fn generate_as(seed: u64, inputs: Inputs, provenance: Provenance) -> Network<H> {
        Network::generate_shaped(seed, inputs.into(), provenance)
    }

    #[must_use]
    pub fn generate_shaped(seed: u64, layout: Layout, provenance: Provenance) -> Network<H> {
        let Layout { inputs, outputs } = layout;
        let mut state = seed;
        let mut draw = |span: i16| {
            let (out, next) = cadence_core::random::splitmix64(state);
            state = next;
            let span_u = u64::from(span.unsigned_abs()) * 2 + 1;
            i16::try_from(out % span_u).unwrap_or(0) - span
        };
        let mut weights = zeroed_columns::<H>();
        for row in &mut weights[..inputs.rows()] {
            fill(&mut row.0, || draw(400));
        }
        let mut bias = [0; H];
        fill(&mut bias, || draw(200));
        let count = outputs.count();
        let mut output = zeroed_outputs::<H>();
        for row in output[..count].as_flattened_mut() {
            fill(&mut row.0, || draw(60));
        }
        let mut output_bias = [0; OUTPUT_BUCKETS];
        fill(&mut output_bias[..count], || draw(500));
        if count == 1 {
            spread(&mut output, &mut output_bias);
        }
        Network {
            weights,
            bias,
            output,
            output_bias,
            origin: Origin {
                inputs,
                outputs,
                provenance,
                trainer: [b'0'; 40],
                manifest: [0; 32],
            },
        }
    }
}

fn zeroed_outputs<const H: usize>() -> Box<[[Row<H>; 2]; OUTPUT_BUCKETS]> {
    Box::new([[Row([0; H]); 2]; OUTPUT_BUCKETS])
}

/// Puts a net's only output layer in every bucket's place, which `evaluate` relies on.
fn spread<const H: usize>(
    output: &mut [[Row<H>; 2]; OUTPUT_BUCKETS],
    bias: &mut [i16; OUTPUT_BUCKETS],
) {
    let (first, first_bias) = (output[0], bias[0]);
    output.fill(first);
    bias.fill(first_bias);
}

fn zeroed_columns<const H: usize>() -> Box<[Row<H>; ROWS]> {
    let mut rows = Vec::with_capacity(ROWS);
    cadence_unsafe::ask_for_huge_pages(rows.spare_capacity_mut());
    rows.resize(ROWS, Row([0; H]));
    rows.into_boxed_slice()
        .try_into()
        .unwrap_or_else(|_| unreachable!("a vector of ROWS columns is ROWS long"))
}

fn fill(cells: &mut [i16], mut next: impl FnMut() -> i16) {
    for cell in cells {
        *cell = next();
    }
}

#[cfg(test)]
mod tests {
    use super::{HIDDEN, Network, Provenance, WIDE, WIDER};

    /// Several nets are held at once, because one could land on a cache line by luck.
    fn assert_rows_start_on_cache_lines<const H: usize>() {
        let nets = [1, 2, 3].map(|seed| Network::<H>::generate(seed, Provenance::Canary));
        for net in &nets {
            for row in net.weights.iter().chain(net.output.as_flattened()) {
                assert_eq!(row.0.as_ptr().addr() % 64, 0, "width {H}");
            }
        }
    }

    #[test]
    fn every_row_of_weights_starts_on_a_cache_line() {
        assert_rows_start_on_cache_lines::<HIDDEN>();
        assert_rows_start_on_cache_lines::<WIDE>();
        assert_rows_start_on_cache_lines::<WIDER>();
    }
}
