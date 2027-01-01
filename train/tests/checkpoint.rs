// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests the scan that loads each saved checkpoint as an export would load it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use cadence_core::features::NUM_INPUTS;
use cadence_nnue::net::{HEADER_LEN, payload_len};
use cadence_nnue::{HIDDEN, Inputs, Network, Provenance, WIDE, WIDER};
use cadence_train::checkpoint::{OUTPUT_SUMS, check_all, check_saved, output_sum};
use cadence_train::export::{FILL, PADDING};

const PLAIN: Inputs = Inputs::Plain;

fn scratch(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("cadence-checkpoint-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

/// The pinned trainer pads a saved file this way.
fn padded(payload: &[u8]) -> Vec<u8> {
    let mut bytes = payload.to_vec();
    for i in 0..payload.len().next_multiple_of(PADDING) - payload.len() {
        bytes.push(FILL[i % FILL.len()]);
    }
    bytes
}

/// Every other weight and every bias is zero.
fn outputs_at(w: i16) -> Vec<u8> {
    outputs_of_width(HIDDEN, w)
}

fn outputs_of_width(hidden: usize, w: i16) -> Vec<u8> {
    let words: Vec<i16> = std::iter::repeat_n(0, NUM_INPUTS * hidden + hidden)
        .chain(std::iter::repeat_n(w, 2 * hidden))
        .chain([0])
        .collect();
    assert_eq!(words.len() * 2, payload_len(hidden));
    padded(
        &words
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect::<Vec<u8>>(),
    )
}

fn save(out: &Path, name: &str, bytes: &[u8]) {
    std::fs::create_dir_all(out.join(name)).expect("a checkpoint directory");
    std::fs::write(out.join(name).join("quantised.bin"), bytes).expect("writes");
}

fn saved<const H: usize>(net: &Network<H>) -> Vec<u8> {
    padded(&net.to_bytes()[HEADER_LEN..])
}

/// A refused checkpoint stops the run, and the one before it must still be recorded. At 256 lanes
/// an output weight of 128 is more than the loader allows for one weight. At 512 a weight of 65 is
/// small enough on its own, but 512 of them at the activation's ceiling could overflow an `i32`.
#[test]
fn a_runs_checkpoints_are_judged_at_its_width() {
    let narrow = saved(&Network::seeded(3, Provenance::SelfPlay));
    let wide = saved(&Network::<WIDE>::generate(3, Provenance::SelfPlay));
    let wider = saved(&Network::<WIDER>::generate(3, Provenance::SelfPlay));
    for (hidden, good, refused) in [
        (HIDDEN, narrow, Some(128)),
        (WIDE, wide, Some(65)),
        (WIDER, wider, None),
    ] {
        let weight: u8 = refused.unwrap_or(5);
        let made = outputs_of_width(hidden, i16::from(weight));
        let sum = u64::from(weight) * 2 * hidden as u64;
        assert_eq!(output_sum(&made, PLAIN), sum, "{hidden}");
        let out = scratch(&format!("width-{hidden}"));
        save(&out, "net-10", &good);
        if refused.is_some() {
            save(&out, "net-20", &made);
        }
        let checked = check_saved(&out, "net", hidden, PLAIN, &mut BTreeSet::new());
        let sums = std::fs::read_to_string(out.join(OUTPUT_SUMS));
        let _ = std::fs::remove_dir_all(&out);
        match (checked, refused) {
            (Err(error), Some(_)) => assert!(error.contains("net-20"), "{hidden}: {error}"),
            (Ok(()), None) => {}
            (checked, _) => panic!("{hidden}: {checked:?}"),
        }
        let want = format!("net-10\t{}\n", output_sum(&good, PLAIN));
        assert_eq!(sums.ok(), Some(want), "{hidden}");
    }
}

/// A file shorter than a whole checkpoint is taken to be one that is still being written.
#[test]
fn a_checkpoint_still_being_written_is_left_for_the_next_scan() {
    let out = scratch("partial");
    let whole = outputs_at(1);
    save(&out, "net-10", &whole[..whole.len() / 2]);
    let mut seen = BTreeSet::new();
    let first = check_saved(&out, "net", HIDDEN, PLAIN, &mut seen);
    let early = out.join(OUTPUT_SUMS).exists();
    save(&out, "net-10", &whole);
    let second = check_saved(&out, "net", HIDDEN, PLAIN, &mut seen);
    let sums = std::fs::read_to_string(out.join(OUTPUT_SUMS));
    let _ = std::fs::remove_dir_all(&out);
    first.expect("a partial file is not judged");
    second.expect("the whole file loads");
    assert!(!early, "a partial file was recorded");
    assert_eq!(
        sums.expect("the sums file"),
        format!("net-10\t{}\n", 2 * HIDDEN)
    );
}

/// `net-20` is one byte short, so no scan could have loaded it.
#[test]
fn an_expected_checkpoint_never_loaded_is_refused_after_training() {
    let out = scratch("expected");
    let whole = outputs_at(1);
    save(&out, "net-10", &whole);
    save(&out, "net-20", &whole[..whole.len() - 1]);
    let expected = [out.join("net-10"), out.join("net-20")];
    let refused = check_all(&out, "net", HIDDEN, PLAIN, &expected, &mut BTreeSet::new());
    save(&out, "net-20", &whole);
    let checked = check_all(&out, "net", HIDDEN, PLAIN, &expected, &mut BTreeSet::new());
    let _ = std::fs::remove_dir_all(&out);
    let error = refused.expect_err("a checkpoint never loaded passed");
    assert!(error.contains("net-20"), "{error}");
    assert_eq!(checked.expect("both load"), 2);
}

/// A bucketed net has four times the input rows, so its file is longer and its output weights come
/// later in it. A plain run must not take such a file for one of its own.
#[test]
fn a_bucketed_runs_checkpoints_are_judged_by_its_layout() {
    let bucketed = Inputs::Bucketed;
    let words: Vec<i16> = std::iter::repeat_n(0, bucketed.rows() * HIDDEN + HIDDEN)
        .chain(std::iter::repeat_n(3, 2 * HIDDEN))
        .chain([0])
        .collect();
    let payload: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    assert_eq!(payload.len(), bucketed.payload_len(HIDDEN));
    let good = padded(&payload);
    assert_eq!(output_sum(&good, bucketed), 3 * 2 * HIDDEN as u64);
    let out = scratch("bucketed");
    save(&out, "net-10", &good);
    let expected = [out.join("net-10")];
    let mut seen = BTreeSet::new();
    let loaded = check_all(&out, "net", HIDDEN, bucketed, &expected, &mut seen);
    let mut unseen = BTreeSet::new();
    let as_plain = check_all(&out, "net", HIDDEN, PLAIN, &expected, &mut unseen);
    let _ = std::fs::remove_dir_all(&out);
    assert_eq!(loaded, Ok(1));
    let why = as_plain.expect_err("a bucketed file passed as a plain run's");
    assert!(why.contains("net-10"), "{why}");
}
