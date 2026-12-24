// SPDX-License-Identifier: GPL-3.0-or-later

//! `make_move` returns what it changed as `DirtyPieces`, which perft never looks at, so it could be
//! wrong with every count right. Here the changes are applied to the network's inputs, where taking
//! off a piece that is not there shows as a -1 and putting on one that is there already shows as a
//! 2.

mod support;

use cadence_core::types::{Colour, Square};
use cadence_core::{NUM_INPUTS, feature_index};
use support::generative as generate;

const WALKS: usize = 400;
const PLIES_PER_WALK: usize = 40;

/// How many pieces stand behind each of the network's inputs, which must always be 0 or 1.
fn occupancy(board: &cadence_core::Board, persp: Colour) -> Vec<i32> {
    let mut v = vec![0i32; NUM_INPUTS];
    for i in 0..64u8 {
        let sq = Square::new(i);
        if let Some(piece) = board.piece_at(sq) {
            v[feature_index(persp, piece, sq)] += 1;
        }
    }
    v
}

#[test]
fn dirty_pieces_reproduce_the_feature_space_delta() {
    let seeds = generate::walk_seeds();
    let mut rng = generate::Rng::new(0x0D1B_7ED0_C0FF_EE01);

    for walk in 0..WALKS {
        let fen = &seeds[walk % seeds.len()];
        let mut board = cadence_core::Board::from_fen(fen)
            .unwrap_or_else(|e| panic!("walk {walk}: FEN rejected ({e:?})\n  {fen}"));

        for ply in 0..PLIES_PER_WALK {
            let legal = generate::legal(&board);
            if legal.is_empty() {
                break;
            }
            let m = legal[rng.below(legal.len())];
            let uci = m.to_uci_chess960();

            for persp in [Colour::White, Colour::Black] {
                let before = occupancy(&board, persp);

                let dirty = board.make_move(m);
                let after = occupancy(&board, persp);
                board.unmake_move(m);

                let entries = dirty.as_slice();
                assert!(
                    entries.len() <= cadence_core::MAX_DIRTY,
                    "walk {walk} ply {ply} {uci}: {} entries exceeds MAX_DIRTY",
                    entries.len()
                );
                assert!(
                    entries.len() <= cadence_core::MAX_DIRTY_REACHABLE,
                    "walk {walk} ply {ply} {uci}: {} entries; the reachable maximum is {}, so \
                     either this is a bug or the proof in the design is wrong",
                    entries.len(),
                    cadence_core::MAX_DIRTY_REACHABLE
                );

                let ctx = format!("walk {walk} ply {ply} {uci} {persp:?}\n  from {fen}");
                let mut v = before.clone();

                // `DirtyPieces` asks for every removal before any addition. The order cannot matter
                // for these inputs, because no move takes off and puts on the same piece on the
                // same square, so `make_unmake_walk.rs` tests it on the board's squares.
                for e in entries {
                    if let Some(from) = e.from.get() {
                        let i = feature_index(persp, e.piece, from);
                        v[i] -= 1;
                        assert!(
                            (0..=1).contains(&v[i]),
                            "{ctx}: feature {i} left {{0,1}} at {} during subtraction",
                            v[i]
                        );
                    }
                }
                for e in entries {
                    if let Some(to) = e.to.get() {
                        let i = feature_index(persp, e.piece, to);
                        v[i] += 1;
                        assert!(
                            (0..=1).contains(&v[i]),
                            "{ctx}: feature {i} left {{0,1}} at {} during addition",
                            v[i]
                        );
                    }
                }
                assert_eq!(v, after, "{ctx}: delta does not reach the post-move vector");

                for e in entries {
                    if let Some(to) = e.to.get() {
                        v[feature_index(persp, e.piece, to)] -= 1;
                    }
                }
                for e in entries {
                    if let Some(from) = e.from.get() {
                        v[feature_index(persp, e.piece, from)] += 1;
                    }
                }
                assert_eq!(
                    v, before,
                    "{ctx}: inverse delta does not restore the pre-move vector"
                );
            }

            board.make_move(m);
        }
    }
}

/// No castle leaves both pieces where they were, which `castling_layout.rs` checks for all 960
/// start arrays.
#[test]
fn only_a_null_move_produces_an_empty_delta() {
    let seeds = generate::walk_seeds();
    let mut rng = generate::Rng::new(0x5EED_0000_0000_0001);

    for walk in 0..WALKS {
        let fen = &seeds[walk % seeds.len()];
        let mut board = cadence_core::Board::from_fen(fen)
            .unwrap_or_else(|e| panic!("walk {walk}: FEN rejected ({e:?})\n  {fen}"));

        for _ in 0..PLIES_PER_WALK {
            let legal = generate::legal(&board);
            if legal.is_empty() {
                break;
            }
            let m = legal[rng.below(legal.len())];
            let dirty = board.make_move(m);
            assert!(
                !dirty.as_slice().is_empty(),
                "{} produced an empty delta; only a null move may\n  {fen}",
                m.to_uci_chess960()
            );
        }
    }
}
