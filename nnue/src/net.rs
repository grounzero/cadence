// SPDX-License-Identifier: GPL-3.0-or-later

//! The network's shape, its file and its loading: a 128-byte header naming the format, the
//! architecture, the trainer and the provenance, then the weights, refused at load if any could overflow.

use cadence_core::features::{KING_BUCKETS, NUM_INPUTS};

mod any;
mod error;
mod header;

pub use any::AnyNetwork;
pub use error::LoadError;
use header::{INPUTS_AT, OUTPUTS_AT, Origin, read_header, write_header};
pub use header::{LEELA_MIX, Provenance};

/// Units a perspective at the narrow width, which every width-generic type here takes unless told
/// otherwise. The shipped net may be wider, so a caller that loads it takes `AnyNetwork`.
pub const HIDDEN: usize = 256;
/// The second width a net may have; its header names which it is.
pub const WIDE: usize = 512;
/// The third width, whose output layer is summed in blocks of `OUTPUT_BLOCK` lanes.
pub const WIDER: usize = 768;
/// The lanes of one perspective the output layer sums in 32 bits; a wider net's blocks add in 64.
pub const OUTPUT_BLOCK: usize = 512;
/// The activation's ceiling and the feature layer's scale.
pub const QA: i32 = 255;
/// The output layer's scale.
pub const QB: i32 = 64;
/// Centipawns per unit of the trained output.
pub const SCALE: i32 = 400;
/// The output layers a net may hold, one picked by the count of pieces on the board.
pub const OUTPUT_BUCKETS: usize = 8;

pub const HEADER_LEN: usize = 128;
/// The feature weights, their biases, both perspectives' output weights and the output bias, for a
/// first layer of one row a piece and square; `Inputs::payload_len` is any layout's.
#[must_use]
pub const fn payload_len(hidden: usize) -> usize {
    Inputs::Plain.payload_len(hidden)
}
/// A net of the narrow width's payload.
pub const PAYLOAD_LEN: usize = payload_len(HIDDEN);

/// The net this build ships, read in from one fixed path when the crate compiles and replaced at
/// each promotion; an empty file ships none.
pub const EMBEDDED: &[u8] = include_bytes!("../net.cdnn");

/// At most 32 pieces stand on a board, so no lane ever sums more feature weights than this.
const MAX_ACTIVE: usize = 32;
/// The first-layer rows every net is stored at, the widest layout's, so an update indexes a
/// length known at compile time. A narrower layout fills the first rows and the rest stay zero.
const ROWS: usize = KING_BUCKETS * NUM_INPUTS;

/// How a perspective's pieces index the first layer: as they stand, or with the board flipped left
/// to right while that perspective's own king is on files e to h. `Bucketed` flips it so too, and
/// reads the block of rows its own king's bucket names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inputs {
    Plain,
    Mirrored,
    Bucketed,
}

impl Inputs {
    /// The first layer's rows: one a piece and square, and under `Bucketed` as many a king bucket.
    #[must_use]
    pub const fn rows(self) -> usize {
        match self {
            Inputs::Plain | Inputs::Mirrored => NUM_INPUTS,
            Inputs::Bucketed => KING_BUCKETS * NUM_INPUTS,
        }
    }

    /// The bytes of weights a net of this layout holds at `hidden` units a perspective.
    #[must_use]
    pub const fn payload_len(self, hidden: usize) -> usize {
        self.payload_len_with(Outputs::One, hidden)
    }

    /// The same for a net of `outputs` output layers, each holding both perspectives' weights and
    /// a bias.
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

    /// The layout a header's byte asks for, plain where it names none. A length or an inputs word
    /// is weighed against the rows it implies before the byte itself is refused.
    fn implied(byte: u8) -> Inputs {
        Inputs::named(byte).unwrap_or(Inputs::Plain)
    }
}

/// How many output layers a net holds: one, or one for each band of pieces on the board that
/// `output_bucket` names.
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

    /// The count a header's byte asks for, one where it names none, so a length is weighed before
    /// the byte itself is refused.
    fn implied(byte: u8) -> Outputs {
        Outputs::named(byte).unwrap_or(Outputs::One)
    }
}

/// A net's first layer and its output layers together, which fix its file's length at a width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub inputs: Inputs,
    pub outputs: Outputs,
}

impl Layout {
    /// The bytes of weights a net of this layout holds at `hidden` units a perspective.
    #[must_use]
    pub const fn payload_len(self, hidden: usize) -> usize {
        self.inputs.payload_len_with(self.outputs, hidden)
    }
}

/// One output layer, as every net had before output layers were read.
impl From<Inputs> for Layout {
    fn from(inputs: Inputs) -> Layout {
        Layout {
            inputs,
            outputs: Outputs::One,
        }
    }
}

/// The output layer a board of `pieces` pieces reads: four pieces a band from two, the last band
/// holding thirty to thirty-two. The trainer's material count picks it the same way.
#[must_use]
pub fn output_bucket(pieces: u32) -> usize {
    let band = usize::try_from(pieces.saturating_sub(2) / 4).unwrap_or(usize::MAX);
    band.min(OUTPUT_BUCKETS - 1)
}

/// The weights, laid out as the trainer exports them: one column of `H` per input feature, `H`
/// being the hidden width the header names. A bucketed net's columns stand a king bucket at a time.
pub struct Network<const H: usize = HIDDEN> {
    pub(crate) weights: Box<[[i16; H]; ROWS]>,
    pub(crate) bias: [i16; H],
    /// Each output layer's weights, the side to move's perspective first, then the other's. A
    /// one-output net holds its layer in every place, so evaluation indexes by bucket alike.
    pub(crate) output: Box<[[[i16; H]; 2]; OUTPUT_BUCKETS]>,
    pub(crate) output_bias: [i16; OUTPUT_BUCKETS],
    origin: Origin,
}

/// The narrow width's names, so a caller that never asks for a width gets 256 units a perspective.
/// `AnyNetwork` holds a net of any width this build reads.
impl Network {
    /// # Errors
    ///
    /// A file of the wrong length or header, or weights that could overflow, named by `LoadError`.
    pub fn from_bytes(bytes: &[u8]) -> Result<Network, LoadError> {
        Network::load(bytes)
    }

    /// A trainer's weights in file order, behind a header naming where they came from, loaded and
    /// checked as a file is.
    ///
    /// # Errors
    ///
    /// As `from_bytes`: a payload of the wrong length, a trainer commit or provenance the header
    /// cannot hold, or weights that could overflow.
    pub fn from_payload(
        payload: &[u8],
        provenance: Provenance,
        trainer: &str,
        manifest: [u8; 32],
    ) -> Result<Network, LoadError> {
        Network::load_payload(payload, provenance, trainer, manifest)
    }

    /// The loader for any net that generates data: `from_bytes`, and a self-play provenance.
    ///
    /// # Errors
    ///
    /// As `from_bytes`, `LoadError::Canary` for a canary net, and `LoadError::NotSelfPlay` for a
    /// net trained on an external dataset.
    pub fn for_datagen(bytes: &[u8]) -> Result<Network, LoadError> {
        Network::load_for_datagen(bytes)
    }

    /// The loader for the net a build ships: `None` for no bytes, else a self-play net or one
    /// naming `LEELA_MIX`, which play and the bench take and datagen does not.
    #[must_use]
    pub fn shipped(bytes: &[u8]) -> Option<Result<Network, LoadError>> {
        (!bytes.is_empty()).then(|| Network::load_shipped(bytes))
    }

    /// A net from seeded weights small enough to load, for tests and timing.
    #[must_use]
    pub fn seeded(seed: u64, provenance: Provenance) -> Network {
        Network::generate(seed, provenance)
    }
}

impl<const H: usize> Network<H> {
    /// `from_bytes` at width `H`, refusing a header that names another. The length is weighed
    /// first, against the rows and output layers the header's two layout bytes imply.
    ///
    /// # Errors
    ///
    /// A file of the wrong length or header, or weights that could overflow, named by `LoadError`.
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
        fill(
            weights[..origin.inputs.rows()].as_flattened_mut(),
            &mut next,
        );
        let mut bias = [0; H];
        fill(&mut bias, &mut next);
        let count = origin.outputs.count();
        let mut output = zeroed_outputs::<H>();
        for layer in &mut output[..count] {
            fill(layer.as_flattened_mut(), &mut next);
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

    /// `from_payload` at width `H`.
    ///
    /// # Errors
    ///
    /// As `load`: a payload of the wrong length, a trainer commit or provenance the header cannot
    /// hold, or weights that could overflow.
    pub fn load_payload(
        payload: &[u8],
        provenance: Provenance,
        trainer: &str,
        manifest: [u8; 32],
    ) -> Result<Network<H>, LoadError> {
        Network::load_payload_as(payload, Inputs::Plain, provenance, trainer, manifest)
    }

    /// `load_payload` behind a header naming `inputs`, the layout the weights were trained with.
    ///
    /// # Errors
    ///
    /// As `load_payload`.
    pub fn load_payload_as(
        payload: &[u8],
        inputs: Inputs,
        provenance: Provenance,
        trainer: &str,
        manifest: [u8; 32],
    ) -> Result<Network<H>, LoadError> {
        Network::load_payload_shaped(payload, inputs.into(), provenance, trainer, manifest)
    }

    /// `load_payload_as` behind a header naming the output layers too, as `layout` has them.
    ///
    /// # Errors
    ///
    /// As `load_payload`.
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

    /// `for_datagen` at width `H`.
    ///
    /// # Errors
    ///
    /// As `load`, `LoadError::Canary` for a canary net, and `LoadError::NotSelfPlay` for a net
    /// trained on an external dataset.
    pub fn load_for_datagen(bytes: &[u8]) -> Result<Network<H>, LoadError> {
        let net = Network::<H>::load(bytes)?;
        match &net.origin.provenance {
            Provenance::SelfPlay => Ok(net),
            Provenance::Canary => Err(LoadError::Canary),
            Provenance::External(name) => Err(LoadError::NotSelfPlay(name.clone())),
        }
    }

    /// `shipped`'s answer at width `H`.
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

    /// The input layout the header names, which every index into the first layer follows.
    #[must_use]
    pub fn inputs(&self) -> Inputs {
        self.origin.inputs
    }

    /// The output layers the header names, which `evaluate`'s bucket picks among.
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

    /// The trainer crate's commit, as 40 hexadecimal digits.
    #[must_use]
    pub fn trainer(&self) -> String {
        self.origin.trainer.iter().map(|&b| char::from(b)).collect()
    }

    #[must_use]
    pub fn manifest(&self) -> [u8; 32] {
        self.origin.manifest
    }

    /// The file `load` reads, for a net built in memory.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let (inputs, outputs) = (self.origin.inputs, self.origin.outputs);
        let mut out = write_header(&self.origin, H).to_vec();
        out.reserve(inputs.payload_len_with(outputs, H));
        let count = outputs.count();
        let words = self.weights[..inputs.rows()]
            .iter()
            .flatten()
            .chain(&self.bias)
            .chain(self.output[..count].iter().flatten().flatten())
            .chain(&self.output_bias[..count]);
        for w in words {
            out.extend_from_slice(&w.to_le_bytes());
        }
        out
    }

    /// No lane, product or sum the inference forms may overflow, so every build and every target
    /// computes the same numbers. A lane is bounded within each king bucket's rows, since a
    /// perspective reads all its pieces from one bucket.
    fn check(&self) -> Result<(), LoadError> {
        let mut magnitudes = [0_i64; NUM_INPUTS];
        for lane in 0..H {
            for bucket in self.weights[..self.origin.inputs.rows()]
                .as_chunks::<NUM_INPUTS>()
                .0
            {
                for (m, column) in magnitudes.iter_mut().zip(bucket) {
                    *m = i64::from(column[lane]).abs();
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
            for (i, &weight) in weights.iter().enumerate() {
                if !(-127..=127).contains(&weight) {
                    let index = perspective * H + i;
                    return Err(LoadError::OutputWeight { index, weight });
                }
            }
            // Each block is summed in `i32` by the evaluation, so each is bounded alone.
            for block in weights.chunks(OUTPUT_BLOCK) {
                let magnitudes: i64 = block.iter().map(|&w| i64::from(w).abs()).sum();
                let bound = i64::from(QA * QA) * magnitudes;
                if bound > i64::from(i32::MAX) {
                    return Err(LoadError::OutputSum { bound });
                }
            }
        }
        Ok(())
    }

    /// `seeded` at width `H`, its output weights drawn small enough that the wide net's sum loads.
    #[must_use]
    pub fn generate(seed: u64, provenance: Provenance) -> Network<H> {
        Network::generate_as(seed, Inputs::Plain, provenance)
    }

    /// `generate` with the rows of `inputs`, behind a header that names it.
    #[must_use]
    pub fn generate_as(seed: u64, inputs: Inputs, provenance: Provenance) -> Network<H> {
        Network::generate_shaped(seed, inputs.into(), provenance)
    }

    /// `generate_as` with the output layers `layout` names, each drawn in turn.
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
        fill(weights[..inputs.rows()].as_flattened_mut(), || draw(400));
        let mut bias = [0; H];
        fill(&mut bias, || draw(200));
        let count = outputs.count();
        let mut output = zeroed_outputs::<H>();
        for layer in &mut output[..count] {
            fill(layer.as_flattened_mut(), || draw(60));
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

fn zeroed_outputs<const H: usize>() -> Box<[[[i16; H]; 2]; OUTPUT_BUCKETS]> {
    Box::new([[[0; H]; 2]; OUTPUT_BUCKETS])
}

/// A one-output net's layer and bias copied into every bucket's place.
fn spread<const H: usize>(
    output: &mut [[[i16; H]; 2]; OUTPUT_BUCKETS],
    bias: &mut [i16; OUTPUT_BUCKETS],
) {
    let (first, first_bias) = (output[0], bias[0]);
    output.fill(first);
    bias.fill(first_bias);
}

fn zeroed_columns<const H: usize>() -> Box<[[i16; H]; ROWS]> {
    vec![[0; H]; ROWS]
        .into_boxed_slice()
        .try_into()
        .unwrap_or_else(|_| unreachable!("a vector of ROWS columns is ROWS long"))
}

fn fill(cells: &mut [i16], mut next: impl FnMut() -> i16) {
    for cell in cells {
        *cell = next();
    }
}
