// SPDX-License-Identifier: GPL-3.0-or-later

//! A run records its result share beside its checkpoints, and validation reads it from there
//! instead of assuming a default.

mod common;

use cadence_train::data::{record_result_share, run_result_share};
use cadence_train::validate::{score_note, score_share};
use common::scratch;

#[test]
fn validation_reads_the_result_share_its_run_recorded() {
    let run = scratch("result-share");
    let recorded = record_result_share(&run, 0.3);
    let read = run_result_share(&run, None);
    let same = run_result_share(&run, Some(0.3));
    let other = run_result_share(&run, Some(0.75));
    let empty = scratch("result-share-none");
    let none = run_result_share(&empty, None);
    let given = run_result_share(&empty, Some(0.75));
    let _ = std::fs::remove_dir_all(&run);
    let _ = std::fs::remove_dir_all(&empty);
    recorded.expect("the share is recorded");
    assert_eq!(read.map(|s| s.to_string()), Ok("0.3".to_string()));
    assert_eq!(same.map(|s| s.to_string()), Ok("0.3".to_string()));
    assert!(
        other.is_err_and(|e| e.contains("0.75") && e.contains("0.3")),
        "a share given that differs from the run's was taken"
    );
    assert!(none.is_err(), "a run that recorded no share was read");
    assert!(given.is_err(), "a given share stood in for a run's record");
}

/// Nets trained with different shares can be compared only at one share, so a loss may be scored at
/// another than the run's. Each line must then say which one it used.
#[test]
fn a_loss_may_be_scored_at_another_share_and_says_which() {
    assert_eq!(
        score_share(0.75, None).map(|s| s.to_string()),
        Ok("0.75".to_string())
    );
    assert_eq!(
        score_share(0.75, Some(0.5)).map(|s| s.to_string()),
        Ok("0.5".to_string())
    );
    assert!(
        score_share(0.75, Some(1.5)).is_err(),
        "a share past 1 was taken"
    );
    assert_eq!(
        score_note(0.75, 0.75),
        "scored at result share 0.75, the run's"
    );
    assert_eq!(
        score_note(0.5, 0.75),
        "scored at result share 0.5, not the run's 0.75"
    );
}
