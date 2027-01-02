// SPDX-License-Identifier: GPL-3.0-or-later

//! Faults in a net's header, each given to six of the ways into the loader. Each answer is held to
//! `header_refusals.txt`, so that a change to the header's parsing cannot let a bad file in or
//! refuse it by another name.

use std::fmt::Write as _;

use cadence_nnue::net::HEADER_LEN;
use cadence_nnue::{AnyNetwork, HIDDEN, Inputs, LoadError, Network, Provenance, WIDE};

const WANT: &str = include_str!("header_refusals.txt");

fn sound() -> Vec<(&'static str, Vec<u8>)> {
    let wide = |inputs| Network::<WIDE>::generate_as(0xc0de, inputs, Provenance::SelfPlay);
    vec![
        (
            "narrow plain",
            Network::<HIDDEN>::generate(0xc0de, Provenance::SelfPlay).to_bytes(),
        ),
        ("wide plain", wide(Inputs::Plain).to_bytes()),
        ("wide mirrored", wide(Inputs::Mirrored).to_bytes()),
        ("wide bucketed", wide(Inputs::Bucketed).to_bytes()),
    ]
}

type Fault = (&'static str, fn(&mut Vec<u8>));

/// The offsets are written out here and not taken from the code, because they are the file format
/// and must not change with the code.
const FAULTS: &[Fault] = &[
    ("nothing", |_| {}),
    ("another magic", |b| b[0] ^= 1),
    ("format 2", |b| b[4] = 2),
    ("inputs 769", |b| {
        b[6..8].copy_from_slice(&769_u16.to_le_bytes());
    }),
    ("width 384", |b| {
        b[8..10].copy_from_slice(&384_u16.to_le_bytes());
    }),
    ("width 256", |b| {
        b[8..10].copy_from_slice(&256_u16.to_le_bytes());
    }),
    ("width 512", |b| {
        b[8..10].copy_from_slice(&512_u16.to_le_bytes());
    }),
    ("width 768", |b| {
        b[8..10].copy_from_slice(&768_u16.to_le_bytes());
    }),
    ("width 1024", |b| {
        b[8..10].copy_from_slice(&1024_u16.to_le_bytes());
    }),
    ("activation 1", |b| b[10] = 1),
    ("provenance length 0", |b| b[11] = 0),
    ("provenance length 33", |b| b[11] = 33),
    ("QA 254", |b| b[12] = 254),
    ("QB 65", |b| b[14] = 65),
    ("scale 401", |b| {
        b[16..18].copy_from_slice(&401_u16.to_le_bytes());
    }),
    ("layout 0", |b| b[18] = 0),
    ("layout 1", |b| b[18] = 1),
    ("layout 2", |b| b[18] = 2),
    ("layout 3", |b| b[18] = 3),
    ("a reserved byte", |b| b[23] = 1),
    ("an upper-case trainer digit", |b| b[24] = b'A'),
    ("a space in the provenance", |b| b[96] = b' '),
    ("a byte after the provenance", |b| b[127] = 1),
    ("no bytes", Vec::clear),
    ("three bytes", |b| b.truncate(3)),
    ("half a header", |b| b.truncate(HEADER_LEN / 2)),
    ("a header less a byte", |b| b.truncate(HEADER_LEN - 1)),
    ("a header alone", |b| b.truncate(HEADER_LEN)),
    ("a byte short", |b| {
        b.pop();
    }),
    ("a byte long", |b| b.push(0)),
];

fn said<T>(answer: Result<T, LoadError>) -> String {
    answer.map_or_else(|e| e.to_string(), |_| "loads".to_string())
}

fn answers(bytes: &[u8]) -> [(&'static str, String); 6] {
    let head = &bytes[..bytes.len().min(HEADER_LEN)];
    [
        ("either width", said(AnyNetwork::from_bytes(bytes))),
        ("for datagen", said(AnyNetwork::for_datagen(bytes))),
        (
            "length from the header",
            AnyNetwork::file_len(head).map_or_else(|e| e.to_string(), |n| n.to_string()),
        ),
        ("at the narrow width", said(Network::<HIDDEN>::load(bytes))),
        ("at the wide width", said(Network::<WIDE>::load(bytes))),
        (
            "narrow, for datagen",
            said(Network::<HIDDEN>::load_for_datagen(bytes)),
        ),
    ]
}

fn transcript() -> String {
    let mut out = String::new();
    for (shape, bytes) in sound() {
        for (fault, apply) in FAULTS {
            let mut faulty = bytes.clone();
            apply(&mut faulty);
            for (way, answer) in answers(&faulty) {
                let _ = writeln!(out, "{shape} | {fault} | {way} | {answer}");
            }
        }
    }
    out
}

/// Set `CADENCE_WRITE_HEADER_REFUSALS` to a path to write the answers there instead of checking
/// them, which is how `header_refusals.txt` is made again. No other test checks the answer to a
/// width this build does not read at all.
#[test]
fn every_header_fault_is_answered_as_it_was_at_every_way_in() {
    let got = transcript();
    if let Some(path) = std::env::var_os("CADENCE_WRITE_HEADER_REFUSALS") {
        std::fs::write(path, &got).expect("write the answers");
        return;
    }
    for (at, (got, want)) in got.lines().zip(WANT.lines()).enumerate() {
        assert_eq!(got, want, "line {}", at + 1);
    }
    assert_eq!(got.lines().count(), WANT.lines().count(), "the line count");
}

/// Shows that the files the faults are made in are sound, so each refusal above comes from its
/// fault.
#[test]
fn a_sound_file_loads_where_its_width_is_read() {
    for (shape, bytes) in sound() {
        assert!(AnyNetwork::from_bytes(&bytes).is_ok(), "{shape}");
        let narrow = Network::<HIDDEN>::load(&bytes).is_ok();
        let wide = Network::<WIDE>::load(&bytes).is_ok();
        assert_eq!(
            (narrow, wide),
            (shape.starts_with("narrow"), !shape.starts_with("narrow"))
        );
    }
}
