// SPDX-License-Identifier: GPL-3.0-or-later

//! How training data is stored and checked, in one place so that every program that writes or reads
//! it does so in the same way.

#![forbid(unsafe_code)]

pub mod chunk;
pub mod constants;
pub mod crc32;
pub mod durable;
pub mod filter;
pub mod seed;
pub mod sha256;
pub mod stamp;
pub mod trainer;
pub mod values;
