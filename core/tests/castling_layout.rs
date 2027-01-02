// SPDX-License-Identifier: GPL-3.0-or-later

//! Checks every field of `CastlingLayout` for all 960 start arrays and both colours against the
//! castling rules written out plainly. In 552 of each colour's 1,920 castles one of the two pieces
//! does not move, so no code may assume that both do.

mod support;

use cadence_core::bitboard::Bitboard;
use cadence_core::castling::{CastleSide, CastlingLayout, CastlingRights, ci};
use cadence_core::types::{Colour, File, OptSquare, Rank, Square};
use support::generative as generate;

#[test]
fn rights_predicates_over_all_sixteen_values() {
    for bits in 0..16u8 {
        let r = CastlingRights::from_bits(bits);
        assert_eq!(r.bits(), bits);
        assert_eq!(r.zobrist_index(), usize::from(bits));
        assert_eq!(r.is_empty(), bits == 0);
        for c in Colour::ALL {
            for s in CastleSide::ALL {
                assert_eq!(
                    r.has(c, s),
                    bits & (1 << ci(c, s)) != 0,
                    "{bits:04b} {c:?} {s:?}"
                );
            }
            assert_eq!(
                r.any(c),
                bits & CastlingRights::both(c) != 0,
                "{bits:04b} {c:?}"
            );
        }
        for mask in 0..16u8 {
            assert_eq!(r.masked(mask).bits(), bits & mask);
        }
        assert_eq!(r.masked(0xFF), r);
        assert_eq!(r.masked(0), CastlingRights::NONE);
    }
    assert_eq!(
        CastlingRights::from_bits(0xF0),
        CastlingRights::NONE,
        "high bits ignored"
    );
    assert_eq!(CastlingRights::from_bits(0xFF), CastlingRights::ALL);
    assert_eq!(CastlingRights::default(), CastlingRights::NONE);
    assert!(CastlingRights::ALL.has(Colour::Black, CastleSide::Queen));
    assert!(!CastlingRights::NONE.any(Colour::White));
}

/// Includes both ends.
fn segment(a: Square, b: Square) -> Bitboard {
    assert_eq!(a.rank(), b.rank());
    let (lo, hi) = if a.file() <= b.file() { (a, b) } else { (b, a) };
    let mut out = Bitboard::EMPTY;
    for f in lo.file().index()..=hi.file().index() {
        out.set(Square::from_file_rank(
            File::new(u8::try_from(f).expect("fits")),
            a.rank(),
        ));
    }
    out
}

struct Array {
    king: Square,
    /// The kingside rook comes first.
    rooks: [Square; 2],
}

fn array(n: u32, c: Colour) -> Array {
    let rank = Rank::One.relative(c);
    let back = generate::scharnagl(n);
    let king_file = back.find('k').expect("a king");
    let rook_files: Vec<usize> = back.match_indices('r').map(|(i, _)| i).collect();
    assert_eq!(rook_files.len(), 2);
    assert!(rook_files[0] < king_file && king_file < rook_files[1]);
    let sq = |f: usize| Square::from_file_rank(File::new(u8::try_from(f).expect("fits")), rank);
    Array {
        king: sq(king_file),
        rooks: [sq(rook_files[1]), sq(rook_files[0])],
    }
}

fn layout_inputs(n: u32) -> ([OptSquare; 2], [OptSquare; 4]) {
    let w = array(n, Colour::White);
    let b = array(n, Colour::Black);
    (
        [OptSquare::some(w.king), OptSquare::some(b.king)],
        [
            OptSquare::some(w.rooks[0]),
            OptSquare::some(w.rooks[1]),
            OptSquare::some(b.rooks[0]),
            OptSquare::some(b.rooks[1]),
        ],
    )
}

#[test]
fn destinations_are_fixed_by_side_and_paths_are_the_closed_segments() {
    for n in 0..960 {
        let (kings, rooks) = layout_inputs(n);
        let layout = CastlingLayout::new(kings, rooks);
        assert_eq!(layout.king_from, kings, "array {n}");
        assert_eq!(layout.rook_from, rooks, "array {n}");

        for c in Colour::ALL {
            let rank = Rank::One.relative(c);
            let kf = kings[c.index()].get().expect("king");
            for s in CastleSide::ALL {
                let i = ci(c, s);
                let rf = rooks[i].get().expect("rook");
                let (kt_file, rt_file) = match s {
                    CastleSide::King => (File::G, File::F),
                    CastleSide::Queen => (File::C, File::D),
                };
                let kt = Square::from_file_rank(kt_file, rank);
                let rt = Square::from_file_rank(rt_file, rank);
                let ctx = format!("array {n} {c:?} {s:?}: K{kf}->{kt} R{rf}->{rt}");

                assert_eq!(layout.king_to[i].get(), Some(kt), "{ctx}: king_to");
                assert_eq!(layout.rook_to[i].get(), Some(rt), "{ctx}: rook_to");

                let king_path = segment(kf, kt);
                assert_eq!(layout.king_path[i], king_path, "{ctx}: king_path");

                let must = (segment(kf, kt) | segment(rf, rt)) & !(kf.bb() | rf.bb());
                assert_eq!(layout.must_be_empty[i], must, "{ctx}: must_be_empty");
            }
        }
    }
}

#[test]
fn update_mask_clears_exactly_the_rights_a_move_touching_the_square_kills() {
    for n in 0..960 {
        let (kings, rooks) = layout_inputs(n);
        let layout = CastlingLayout::new(kings, rooks);
        for sq in Square::all() {
            let mut expected = 0b1111u8;
            for c in Colour::ALL {
                if kings[c.index()].get() == Some(sq) {
                    expected &= !CastlingRights::both(c);
                }
                for s in CastleSide::ALL {
                    if rooks[ci(c, s)].get() == Some(sq) {
                        expected &= !CastlingRights::bit(c, s);
                    }
                }
            }
            assert_eq!(
                layout.update_mask[sq.index()] & 0b1111,
                expected,
                "array {n}: update_mask[{sq}]"
            );
        }
    }
}

/// The last lines check that Black's two castling slots aren't exchanged.
#[test]
fn absent_rights_have_no_geometry_and_reject_any_occupancy() {
    let none = CastlingLayout::none();
    for i in 0..4 {
        assert!(none.rook_from[i].is_none());
        assert!(none.king_to[i].is_none());
        assert!(none.rook_to[i].is_none());
        assert_eq!(none.king_path[i], Bitboard::EMPTY);
        assert_eq!(none.must_be_empty[i], Bitboard::FULL);
    }
    assert!(none.king_from[0].is_none() && none.king_from[1].is_none());
    for sq in Square::all() {
        assert_eq!(none.update_mask[sq.index()] & 0b1111, 0b1111, "{sq}");
    }

    // With only one right given, the other three slots must stay as `none` leaves them.
    let partial = CastlingLayout::new(
        [OptSquare::some(Square::E1), OptSquare::NONE],
        [
            OptSquare::some(Square::H1),
            OptSquare::NONE,
            OptSquare::NONE,
            OptSquare::NONE,
        ],
    );
    assert_eq!(partial.king_to[0].get(), Some(Square::G1));
    assert_eq!(partial.rook_to[0].get(), Some(Square::F1));
    assert_eq!(partial.king_path[0], segment(Square::E1, Square::G1));
    assert_eq!(partial.must_be_empty[0], Square::F1.bb() | Square::G1.bb());
    for i in 1..4 {
        assert!(partial.rook_from[i].is_none());
        assert_eq!(partial.must_be_empty[i], Bitboard::FULL);
        assert_eq!(partial.king_path[i], Bitboard::EMPTY);
    }
    assert_eq!(partial.update_mask[Square::E1.index()] & 0b1111, 0b1100);
    assert_eq!(partial.update_mask[Square::H1.index()] & 0b1111, 0b1110);
    assert_eq!(partial.update_mask[Square::A1.index()] & 0b1111, 0b1111);
    let none = OptSquare::NONE;
    let black = CastlingLayout::new(
        [none, OptSquare::some(Square::E8)],
        [none, none, OptSquare::some(Square::H8), none],
    );
    assert_eq!(black.king_to[2].get(), Some(Square::G8));
    assert_eq!(black.update_mask[Square::H8.index()] & 0b1111, 0b1011);
}
