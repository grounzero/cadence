// SPDX-License-Identifier: GPL-3.0-or-later

//! A lock is poisoned when a thread panics while holding it. The locks taken through these
//! functions guard values that a panic cannot leave half-written, so a poisoned one is read like
//! any other.

use std::sync::{LockResult, Mutex, MutexGuard, PoisonError};

pub(crate) fn unpoisoned<T>(result: LockResult<T>) -> T {
    result.unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    unpoisoned(mutex.lock())
}
