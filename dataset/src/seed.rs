// SPDX-License-Identifier: GPL-3.0-or-later

//! The run and shuffle seeds a data command takes, in one syntax.

use std::time::{SystemTime, UNIX_EPOCH};

/// Hex, or `fresh` for one drawn from the per-process hasher keys, the time and the process; `None`
/// for neither.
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
