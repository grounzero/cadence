// SPDX-License-Identifier: GPL-3.0-or-later

//! The network's quantised inference: the accumulator a search updates move by move and the output
//! layer read from it, one portable integer source compiled for each target with no `unsafe`.

#![forbid(unsafe_code)]

pub mod accumulator;
pub mod eval;
pub mod net;

pub use accumulator::{Accumulator, AccumulatorStack};
pub use net::{
    AnyNetwork, HIDDEN, Inputs, Layout, LoadError, Network, OUTPUT_BUCKETS, Outputs, Provenance,
    WIDE, WIDER, output_bucket,
};
