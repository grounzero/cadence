// SPDX-License-Identifier: GPL-3.0-or-later

//! The network's evaluation, in integers only so that every target computes the same score: the
//! sums kept as the search moves, and the output layer read from them. The code written for one
//! processor's vector registers is in `cadence_unsafe`, as this crate forbids `unsafe`.

#![forbid(unsafe_code)]

pub mod accumulator;
pub mod eval;
pub mod net;

pub use accumulator::{Accumulator, AccumulatorStack};
pub use net::{
    AnyNetwork, HIDDEN, Inputs, Layout, LoadError, Network, OUTPUT_BUCKETS, Outputs, Provenance,
    WIDE, WIDER, output_bucket,
};
