// SPDX-License-Identifier: GPL-3.0-or-later

//! Nets with an output layer for each range of piece counts: the layer a board picks, the file and
//! its refusals, and the fast output against the reference.

use cadence_core::position::Board;
use cadence_nnue::net::{HEADER_LEN, PAYLOAD_LEN};
use cadence_nnue::{
    AnyNetwork, HIDDEN, Inputs, Layout, LoadError, Network, OUTPUT_BUCKETS, Outputs, Provenance,
    WIDER, output_bucket,
};

const OUTPUTS_AT: usize = 19;

const PIECES: Layout = Layout {
    inputs: Inputs::Bucketed,
    outputs: Outputs::ByPieces,
};

/// From the full set of pieces down to bare kings.
const FENS: [&str; 8] = [
    "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
    "r1bq1rk1/pp2bppp/2n1pn2/3p4/3P4/2NBPN2/PP3PPP/R1BQ1RK1 w - - 0 9",
    "r4rk1/pp3ppp/2n1b3/8/3P4/2N2N2/PP3PPP/R4RK1 b - - 0 15",
    "2r3k1/pp3ppp/4p3/8/3P4/5N2/PP3PPP/2R3K1 w - - 0 24",
    "6k1/pp3ppp/4p3/8/3P4/8/PP3PPP/6K1 b - - 0 30",
    "8/5pk1/4p3/8/3P4/8/5PK1/8 w - - 0 40",
    "8/6k1/8/8/3P4/8/6K1/8 b - - 0 50",
    "8/6k1/8/8/8/8/6K1/8 w - - 0 60",
];

fn boards() -> Vec<Board> {
    FENS.iter()
        .map(|fen| Board::from_fen(fen).expect("a position"))
        .collect()
}

fn pieces_net() -> Network<WIDER> {
    Network::<WIDER>::generate_shaped(0x0b0c, PIECES, Provenance::SelfPlay)
}

/// These are the buckets the trainer's material count gives with eight buckets, and the two must
/// agree.
#[test]
fn a_board_reads_the_band_of_its_piece_count() {
    for (pieces, bucket) in [
        (0, 0),
        (2, 0),
        (5, 0),
        (6, 1),
        (9, 1),
        (10, 2),
        (29, 6),
        (30, 7),
        (32, 7),
    ] {
        assert_eq!(output_bucket(pieces), bucket, "{pieces} pieces");
    }
    assert_eq!(output_bucket(u32::MAX), OUTPUT_BUCKETS - 1);
}

#[test]
fn a_net_of_output_layers_round_trips_through_its_file() {
    let net = pieces_net();
    let bytes = net.to_bytes();
    assert_eq!(bytes[OUTPUTS_AT], 8);
    assert_eq!(bytes.len(), HEADER_LEN + PIECES.payload_len(WIDER));
    assert_eq!(AnyNetwork::file_len(&bytes), Ok(bytes.len()));
    let loaded = Network::<WIDER>::load(&bytes).expect("it loads");
    assert_eq!(loaded.layout(), PIECES);
    assert_eq!(loaded.to_bytes(), bytes);
    let any = AnyNetwork::from_bytes(&bytes).expect("it loads at its width");
    assert_eq!(any.outputs(), Outputs::ByPieces);
}

/// A file written by a trainer that does not know byte 19 holds zero there, so zero must go on
/// meaning one layer at the length a one-layer file has.
#[test]
fn a_one_output_file_names_one_layer_and_keeps_its_length() {
    let net = Network::seeded(0xc0de, Provenance::SelfPlay);
    let bytes = net.to_bytes();
    assert_eq!(bytes[OUTPUTS_AT], 0);
    assert_eq!(bytes.len(), HEADER_LEN + PAYLOAD_LEN);
    let loaded = Network::from_bytes(&bytes).expect("it loads");
    assert_eq!(loaded.outputs(), Outputs::One);
}

#[test]
fn an_unknown_count_or_a_short_file_is_refused() {
    let mut bytes = Network::seeded(0xc0de, Provenance::SelfPlay).to_bytes();
    bytes[OUTPUTS_AT] = 3;
    let unknown = Network::from_bytes(&bytes).err();
    assert_eq!(unknown, Some(LoadError::Outputs(3)));
    bytes[OUTPUTS_AT] = 8;
    let short = Network::from_bytes(&bytes).err();
    let want = HEADER_LEN + Inputs::Plain.payload_len_with(Outputs::ByPieces, HIDDEN);
    let got = bytes.len();
    assert_eq!(short, Some(LoadError::Length { want, got }));
}

/// The layers must also differ somewhere, or reading the wrong one would go unnoticed.
#[test]
fn every_layer_s_fast_output_equals_the_reference() {
    let net = pieces_net();
    let mut differ = false;
    for board in boards() {
        let acc = net.refresh(&board);
        let stm = board.side_to_move();
        let values: Vec<i32> = (0..OUTPUT_BUCKETS)
            .map(|bucket| net.evaluate(&acc, stm, bucket))
            .collect();
        for (bucket, &value) in values.iter().enumerate() {
            let reference = net.evaluate_reference(&acc, stm, bucket);
            assert_eq!(value, reference, "bucket {bucket}");
        }
        differ |= values.windows(2).any(|pair| pair[0] != pair[1]);
    }
    assert!(differ, "every layer gave the same value");
}

#[test]
fn a_one_output_net_reads_alike_in_every_bucket() {
    let net = Network::<WIDER>::generate_as(0x0b0c, Inputs::Bucketed, Provenance::SelfPlay);
    for board in boards() {
        let acc = net.refresh(&board);
        let stm = board.side_to_move();
        let first = net.evaluate(&acc, stm, 0);
        for bucket in 1..OUTPUT_BUCKETS {
            assert_eq!(net.evaluate(&acc, stm, bucket), first, "bucket {bucket}");
        }
    }
}
