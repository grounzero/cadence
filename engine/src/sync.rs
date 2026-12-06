// SPDX-License-Identifier: GPL-3.0-or-later

//! The engine's locks guard plain values, which no panic can leave half-written, so a poisoned one
//! is read as it stands.

use std::sync::{LockResult, Mutex, MutexGuard, PoisonError};

/// A lock's, a wait's or an emptied mutex's value, whether or not a panic poisoned it.
pub(crate) fn unpoisoned<T>(result: LockResult<T>) -> T {
    result.unwrap_or_else(PoisonError::into_inner)
}

/// The guard of `mutex`, poisoned or not.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    unpoisoned(mutex.lock())
}
