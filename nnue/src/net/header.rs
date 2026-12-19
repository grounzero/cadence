// SPDX-License-Identifier: GPL-3.0-or-later

//! The file format's first 128 bytes: where each field sits, what the header names beside the architecture, and the reading and writing of it.

use core::fmt;

use super::{HEADER_LEN, Inputs, LoadError, Outputs, QA, QB, SCALE};

pub(super) const MAGIC: [u8; 4] = *b"CDNN";

pub(super) const FORMAT: u16 = 1;

/// The activation byte naming the one this build computes: clamped to [0, QA], then squared.
const SCRELU: u8 = 0;

/// Each compiled constant the header repeats, at its offset, with the rows its layout has and the
/// width a load asks for, so a file for another build, layout or width is refused.
const fn architecture(rows: usize, hidden: usize) -> [(&'static str, usize, u16); 5] {
    [
        ("inputs", 6, rows as u16),
        ("hidden width", WIDTH_AT, hidden as u16),
        ("QA", 12, QA as u16),
        ("QB", 14, QB as u16),
        ("scale", 16, SCALE as u16),
    ]
}

const WIDTH_AT: usize = 8;

const ACTIVATION_AT: usize = 10;

const PROVENANCE_LEN_AT: usize = 11;

/// The byte naming how pieces index the first layer; a build from before it was read refuses
/// anything but zero here, so a mirrored net never loads as a plain one.
pub(super) const INPUTS_AT: usize = 18;

/// The byte naming the output layers, reserved and zero before it was read, so every earlier file
/// names one.
pub(super) const OUTPUTS_AT: usize = 19;

const RESERVED: core::ops::Range<usize> = 20..24;

/// The trainer crate's commit, 40 lowercase hexadecimal digits.
const TRAINER: core::ops::Range<usize> = 24..64;

/// The SHA-256 of the manifest the training data was built from.
const MANIFEST: core::ops::Range<usize> = 64..96;

/// ASCII without spaces, zero-padded: `self-play`, or the external dataset's name.
const PROVENANCE: core::ops::Range<usize> = 96..HEADER_LEN;

const SELF_PLAY: &str = "self-play";

const CANARY: &str = "canary";

/// The one outside dataset a shipped net may name; datagen refuses it as any other.
pub const LEELA_MIX: &str = "leela-bt4-mix";

/// Where the net's training data came from: only a self-play net may generate more data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Provenance {
    SelfPlay,
    /// A short run on self-play data that rehearses the pipeline, named apart so it is never taken
    /// for the net it rehearses; it never generates data.
    Canary,
    /// Trained on the named dataset, as the one-time validation net is; it never generates data.
    External(String),
}

impl fmt::Display for Provenance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Provenance::SelfPlay => f.write_str(SELF_PLAY),
            Provenance::Canary => f.write_str(CANARY),
            Provenance::External(name) => f.write_str(name),
        }
    }
}

/// What the header names beside the architecture.
pub(super) struct Origin {
    pub(super) inputs: Inputs,
    pub(super) outputs: Outputs,
    pub(super) provenance: Provenance,
    pub(super) trainer: [u8; 40],
    pub(super) manifest: [u8; 32],
}

/// A name the field cannot hold is written so that `read_header` refuses it.
pub(super) fn write_header(origin: &Origin, hidden: usize) -> [u8; HEADER_LEN] {
    let mut out = [0; HEADER_LEN];
    out[..4].copy_from_slice(&MAGIC);
    out[4..6].copy_from_slice(&FORMAT.to_le_bytes());
    for (_, at, value) in architecture(origin.inputs.rows(), hidden) {
        out[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    out[ACTIVATION_AT] = SCRELU;
    out[INPUTS_AT] = origin.inputs.byte();
    out[OUTPUTS_AT] = origin.outputs.byte();
    let name = origin.provenance.to_string();
    out[PROVENANCE_LEN_AT] = u8::try_from(name.len()).unwrap_or(0);
    out[TRAINER].copy_from_slice(&origin.trainer);
    out[MANIFEST].copy_from_slice(&origin.manifest);
    let field = &mut out[PROVENANCE];
    let n = name.len().min(field.len());
    field[..n].copy_from_slice(&name.as_bytes()[..n]);
    out
}

/// The start of a header, read alike whatever is asked of the rest: this build's magic and format,
/// then the width and the layout byte as the file wrote them, neither yet held to anything.
pub(super) fn opening(h: &[u8; HEADER_LEN]) -> Result<(u16, u8), LoadError> {
    let word = |at: usize| u16::from_le_bytes([h[at], h[at + 1]]);
    if h[..4] != MAGIC {
        return Err(LoadError::Magic);
    }
    if word(4) != FORMAT {
        return Err(LoadError::Format(word(4)));
    }
    Ok((word(WIDTH_AT), h[INPUTS_AT]))
}

pub(super) fn read_header(h: &[u8; HEADER_LEN], hidden: usize) -> Result<Origin, LoadError> {
    let word = |at: usize| u16::from_le_bytes([h[at], h[at + 1]]);
    let (_, layout) = opening(h)?;
    let activation = ("activation", ACTIVATION_AT, u16::from(SCRELU));
    let rows = Inputs::implied(layout).rows();
    for (field, at, build) in architecture(rows, hidden) {
        if word(at) != build {
            return Err(LoadError::Architecture {
                field,
                file: word(at),
                build,
            });
        }
    }
    if u16::from(h[activation.1]) != activation.2 {
        let (field, at, build) = activation;
        return Err(LoadError::Architecture {
            field,
            file: u16::from(h[at]),
            build,
        });
    }
    let inputs = Inputs::named(layout).ok_or(LoadError::Inputs(layout))?;
    let byte = h[OUTPUTS_AT];
    let outputs = Outputs::named(byte).ok_or(LoadError::Outputs(byte))?;
    if h[RESERVED].iter().any(|&b| b != 0) {
        return Err(LoadError::Reserved);
    }
    let mut trainer = [0; 40];
    trainer.copy_from_slice(&h[TRAINER]);
    if !trainer
        .iter()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
    {
        return Err(LoadError::Trainer);
    }
    let mut manifest = [0; 32];
    manifest.copy_from_slice(&h[MANIFEST]);
    let n = usize::from(h[PROVENANCE_LEN_AT]);
    let field = &h[PROVENANCE];
    if n == 0 || n > field.len() {
        return Err(LoadError::Provenance);
    }
    let (name, pad) = field.split_at(n);
    if !name.iter().all(u8::is_ascii_graphic) || pad.iter().any(|&b| b != 0) {
        return Err(LoadError::Provenance);
    }
    let name: String = name.iter().map(|&b| char::from(b)).collect();
    let provenance = if name == SELF_PLAY {
        Provenance::SelfPlay
    } else if name == CANARY {
        Provenance::Canary
    } else {
        Provenance::External(name)
    };
    Ok(Origin {
        inputs,
        outputs,
        provenance,
        trainer,
        manifest,
    })
}
