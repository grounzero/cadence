// SPDX-License-Identifier: GPL-3.0-or-later

//! The engine is a library so that tests can call it directly; the program in `main.rs` only picks
//! a subcommand.

#![forbid(unsafe_code)]

pub mod bench;
pub mod continuation_history;
pub mod correction_history;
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
pub mod static_exchange;
mod sync;
pub mod syzygy;
pub mod time;
pub mod transposition_table;
pub mod tune;
pub mod uci;
pub mod version;
