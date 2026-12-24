// SPDX-License-Identifier: GPL-3.0-or-later

//! Reads the seeds that the data commands take, so that they are written alike in every command.

use std::time::{SystemTime, UNIX_EPOCH};

/// Takes a hexadecimal number, or `fresh` for a new seed made from the random keys of the standard
/// library's hasher, the time and the process number. Gives `None` for anything else.
#[must_use]
pub fn parse_seed(value: &str) -> Option<u64> {
    if value == "fresh" {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        return Some(std::hash::BuildHasher::hash_one(
            &std::hash::RandomState::new(),
            (nanos, std::process::id()),
        ));
    }
    u64::from_str_radix(value, 16).ok()
}
