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
    Width(u16),
    Architecture {
        field: &'static str,
        file: u16,
        build: u16,
    },
    Inputs(u8),
    Outputs(u8),
    Reserved,
    Trainer,
    Provenance,
    NotSelfPlay(String),
    NotShipped(String),
    Canary,
    /// The bias and the 32 largest weights, one for each piece a board can hold, could together
    /// leave `i16`.
    Lane {
        lane: usize,
        bound: i64,
    },
    /// Outside -127 to 127, within which the activation's ceiling times the weight always fits
    /// `i16`.
    OutputWeight {
        index: usize,
        weight: i16,
    },
    /// The evaluation adds up a block in `i32`, and this one's largest possible sum does not fit.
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
