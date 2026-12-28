// SPDX-License-Identifier: GPL-3.0-or-later

//! A stopped node returns `ABORTED`, which is not a score. A debug build panics where it is
//! classified as a mate or a decided score, or stored in the table, but a plain comparison does not
//! catch it.

use cadence_engine::score::{self, ABORTED};

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "not a score")]
fn the_stopped_marker_is_refused_where_a_score_is_classified() {
    let _ = score::is_decisive(ABORTED);
}

/// The negation is what a node holds after reading a stopped child.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "not a score")]
fn the_negated_marker_is_refused_too() {
    let _ = score::is_mate(-ABORTED);
}

/// Every score passes through `to_tt` on its way into the table, so refusing the marker there keeps
/// it out.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "not a score")]
fn the_stopped_marker_is_never_stored() {
    let _ = score::to_tt(ABORTED, 1);
}
