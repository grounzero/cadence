// SPDX-License-Identifier: GPL-3.0-or-later

//! The binary in `main.rs` is a thin dispatcher over this library.

#![forbid(unsafe_code)]

pub mod bench;
pub mod capthist;
pub mod conthist;
pub mod corrhist;
pub mod datagen;
pub mod eval;
pub mod help;
pub mod history;
pub mod level;
pub mod perft;
pub mod picker;
pub mod position;
pub mod score;
pub mod search;
pub mod see;
mod sync;
pub mod syzygy;
pub mod time;
pub mod tt;
pub mod tune;
pub mod uci;
pub mod version;
