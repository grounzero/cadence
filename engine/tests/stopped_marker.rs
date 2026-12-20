// SPDX-License-Identifier: GPL-3.0-or-later

//! A stopped search's marker is no score, so a debug build refuses it wherever a score is
//! classified.

use cadence_engine::score::{self, ABORTED};

/// Classifying the marker is a bug, which a debug build catches where it happens.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "not a score")]
fn the_stopped_marker_is_refused_where_a_score_is_classified() {
    let _ = score::is_decisive(ABORTED);
}

/// Its negation too, which is what a parent reading the stopped child would hold.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "not a score")]
fn the_negated_marker_is_refused_too() {
    let _ = score::is_mate(-ABORTED);
}

/// Storing it is refused as well, so no table entry can hold it.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "not a score")]
fn the_stopped_marker_is_never_stored() {
    let _ = score::to_tt(ABORTED, 1);
}
