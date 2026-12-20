// SPDX-License-Identifier: GPL-3.0-or-later

//! Why a net file is refused, worded for the person who has to fix it.

use core::fmt;

use super::header::FORMAT;
use super::{HIDDEN, WIDE, WIDER};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadError {
    Length {
        want: usize,
        got: usize,
    },
    Magic,
    Format(u16),
    /// A hidden width that is none of those this build reads.
    Width(u16),
    /// A constant of the file's architecture that is not the one this build compiles.
    Architecture {
        field: &'static str,
        file: u16,
        build: u16,
    },
    /// An input layout byte that names no layout this build reads.
    Inputs(u8),
    /// An output byte that names no count of output layers this build reads.
    Outputs(u8),
    Reserved,
    Trainer,
    Provenance,
    /// A net that loads but may not generate data, named by its provenance.
    NotSelfPlay(String),
    /// A net trained on an outside dataset no build ships, named by its provenance.
    NotShipped(String),
    /// A canary net, which loads but may not generate data.
    Canary,
    /// A lane whose bias and 32 largest weights could leave `i16`.
    Lane {
        lane: usize,
        bound: i64,
    },
    /// An output weight outside [-127, 127], where the activation times it could leave `i16`.
    OutputWeight {
        index: usize,
        weight: i16,
    },
    /// A block of the output layer whose worst-case sum could leave `i32`.
    OutputSum {
        bound: i64,
    },
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Length { want, got } => write!(f, "{got} bytes where a net is {want}"),
            LoadError::Magic => write!(f, "not a Cadence net file"),
            LoadError::Format(v) => write!(f, "format {v}, where this build reads {FORMAT}"),
            LoadError::Width(w) => {
                write!(
                    f,
                    "hidden width {w}, where this build reads {HIDDEN}, {WIDE} or {WIDER}"
                )
            }
            LoadError::Architecture { field, file, build } => {
                write!(
                    f,
                    "the file's {field} is {file}, where this build's is {build}"
                )
            }
            LoadError::Reserved => write!(f, "the header's reserved bytes are not zero"),
            LoadError::Trainer => write!(f, "the trainer commit is not 40 lowercase hex digits"),
            LoadError::Provenance => write!(f, "the provenance is not 1 to 32 ASCII characters"),
            LoadError::Canary => write!(f, "a canary net, which may not generate data"),
            LoadError::NotShipped(name) => write!(f, "trained on {name}, which no build ships"),
            LoadError::NotSelfPlay(name) => {
                write!(
                    f,
                    "trained on {name}, not self-play, so it may not generate data"
                )
            }
            LoadError::Inputs(v) => {
                write!(
                    f,
                    "input layout {v}, where this build reads 0 plain, 1 mirrored or 2 king buckets"
                )
            }
            LoadError::Outputs(v) => {
                write!(
                    f,
                    "output layers {v}, where this build reads 0 for one or 8 by piece count"
                )
            }
            LoadError::Lane { lane, bound } => {
                write!(
                    f,
                    "lane {lane} could reach {bound}, past the accumulator's 32767"
                )
            }
            LoadError::OutputWeight { index, weight } => {
                write!(f, "output weight {index} is {weight}, outside -127 to 127")
            }
            LoadError::OutputSum { bound } => {
                write!(f, "the output layer could sum to {bound}, past i32")
            }
        }
    }
}
