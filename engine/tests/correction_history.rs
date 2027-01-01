// SPDX-License-Identifier: GPL-3.0-or-later

//! Correction history adjusts the static evaluation by how wrong it was in earlier positions with
//! the same pawns or pieces. These tests check its arithmetic and its limits, and only games can
//! show whether it makes the engine stronger.

use cadence_core::Colour;
use cadence_engine::correction_history::{
    CorrectionHistory, CorrectionKeys, GRAIN, MAX_CORRECTION,
};
use cadence_engine::tune::Tunables;

/// The handcrafted evaluation's parameters, which are never tuned, so the exact figures below stay
/// true.
const HCE: &Tunables = &Tunables::HCE;

const KEY: u64 = 0x1234_5678_9abc_def0;

const A: CorrectionKeys = CorrectionKeys {
    pawn: KEY,
    non_pawn: [KEY; 2],
};

/// With a grain of 1 a small correction would round away to nothing. A very large correction could
/// make an ordinary score look like a forced mate.
const _: () = assert!(GRAIN > 1);
const _: () = assert!(MAX_CORRECTION < 1000);

/// Each of three tables moves `(depth + 1) / 256` of the way to the error, rounded toward zero.
/// No other test works out what a correction comes to.
#[test]
fn a_correction_is_the_weighted_mean_of_the_errors_seen() {
    type Errors = &'static [(i32, u32, u32)];
    let rows: [(&str, Errors, i32); 10] = [
        ("depth 0 weighs 1", &[(256, 0, 1)], 3),
        ("depth 4 weighs 5", &[(256, 4, 1)], 15),
        ("depth 14 weighs 15", &[(256, 14, 1)], 45),
        ("depth 15 weighs 16", &[(256, 15, 1)], 48),
        ("no depth weighs more", &[(256, 1_000, 1)], 48),
        ("a large error counts as 1,024", &[(102_400, 64, 1)], 192),
        ("ten settles at 27 and not 30", &[(10, 0, 10_000)], 27),
        ("and minus ten at -27", &[(-10, 0, 10_000)], -27),
        ("the limit", &[(1_024, 64, 10_000)], MAX_CORRECTION),
        (
            "from one limit to the other",
            &[(1_024, 64, 10_000), (-1_024, 64, 10_000)],
            -MAX_CORRECTION,
        ),
    ];
    for (name, errors, read) in rows {
        for side in Colour::ALL {
            let mut t = CorrectionHistory::new();
            for &(error, depth, times) in errors {
                for _ in 0..times {
                    t.update(HCE, &A, side, error, depth);
                }
            }
            assert_eq!(t.correction(&A, side), read, "{name}: {side:?}");
            assert_eq!(t.correction(&A, side.flip()), 0, "{name}: not {side:?}");
        }
    }
}

#[test]
fn an_error_learned_with_one_set_of_pieces_is_not_read_whole_with_another() {
    let board = |black: char, white: char| {
        let fen = format!("4k3/pp3ppp/2{black}5/8/8/2{white}5/PP3PPP/4K3 w - - 0 1");
        Board::from_fen(&fen).expect("a fen")
    };
    let knights = board('n', 'N');
    let mut t = CorrectionHistory::new();
    for _ in 0..10_000 {
        let left = 100 - t.correction_at(&knights);
        t.update_at(HCE, &knights, left, 64);
    }
    let learned = t.correction_at(&knights);
    assert!(learned > 0, "the error was not learned with knights");
    for (black, white) in [('r', 'N'), ('n', 'R')] {
        let read = t.correction_at(&board(black, white));
        assert!(
            read < learned,
            "{black} and {white} read {read} of the {learned} learned with knights"
        );
    }
}

#[test]
fn a_side_s_key_moves_with_its_own_pieces_and_not_with_pawns_or_the_other_side() {
    let keys = |fen: &str| CorrectionKeys::of(&Board::from_fen(fen).expect("a fen"));
    let base = keys("4k3/pp3ppp/2n5/8/8/2N5/PP3PPP/4K3 w - - 0 1");
    let pawns = keys("4k3/p4ppp/1pn5/8/8/2N1P3/PP3P1P/4K3 w - - 0 1");
    let black = keys("4k3/pp3ppp/2r5/8/8/2N5/PP3PPP/4K3 w - - 0 1");
    let white = keys("4k3/pp3ppp/2n5/8/8/2N5/PP3PPP/3K4 w - - 0 1");
    let (w, b) = (Colour::White.index(), Colour::Black.index());
    assert_ne!(pawns.pawn, base.pawn);
    assert_eq!(
        pawns.non_pawn, base.non_pawn,
        "pawns move neither side's key"
    );
    assert_eq!(black.non_pawn[w], base.non_pawn[w]);
    assert_ne!(
        black.non_pawn[b], base.non_pawn[b],
        "a black knight became a rook"
    );
    assert_eq!(white.non_pawn[b], base.non_pawn[b]);
    assert_ne!(white.non_pawn[w], base.non_pawn[w], "the white king moved");
}

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::START_FEN;
use cadence_core::position::Board;
use cadence_engine::search::Limits;
use support::table;

/// Deep enough that the search writes and reads the table many times, and shallow enough to stay
/// quick.
const DEPTH: u32 = 8;

#[test]
fn the_search_both_writes_and_reads_the_table() {
    let (stop, tt) = (AtomicBool::new(false), table());
    let mut s = support::search(Limits::depth(DEPTH), &stop, &tt);
    s.run(&mut support::position(START_FEN), &mut std::io::sink());
    assert!(
        s.corrhist_updates() > 0,
        "a search of this depth folds observations in"
    );
    assert!(
        s.corrhist_applied() > 0,
        "and reads a non-zero correction back at some node, \
         or the table is write-only and the rule is inert"
    );
}
