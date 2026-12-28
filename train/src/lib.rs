// SPDX-License-Identifier: GPL-3.0-or-later

//! The parts of the trainer that need no GPU, kept apart from the recipe in `main` so that their
//! tests run without one.

#![forbid(unsafe_code)]

pub mod book;
pub mod checkpoint;
pub mod data;
pub mod export;
pub mod help;
pub mod overfit;
pub mod schedule;
pub mod validate;
