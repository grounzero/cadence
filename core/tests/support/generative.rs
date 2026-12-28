// SPDX-License-Identifier: GPL-3.0-or-later

//! Random but repeatable positions, for tests of what must hold in every position. Every run makes
//! the same ones, so a failure can be reproduced.

use cadence_core::position::Board;
use cadence_core::types::{Colour, PieceType};
use cadence_core::{FenStyle, Move, generate_legal};

/// This is splitmix64 with a seed the test chooses. The standard library's `RandomState` differs in
/// every run, so a failure found with it could not be run again.
pub struct Rng(u64);

impl Rng {
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        assert!(n > 0, "below(0)");
        usize::try_from(self.next_u64() % n as u64).expect("fits")
    }
}

/// Must stay in this order, which Scharnagl's numbering of the 960 start arrays depends on.
const KNIGHT_PLACEMENTS: [(usize, usize); 10] = [
    (0, 1),
    (0, 2),
    (0, 3),
    (0, 4),
    (1, 2),
    (1, 3),
    (1, 4),
    (2, 3),
    (2, 4),
    (3, 4),
];

/// The back rank of start array `n` in Scharnagl's numbering, where 518 is the ordinary one.
/// `scharnagl_matches_the_corpus` checks it against the perft corpus.
#[must_use]
pub fn scharnagl(n: u32) -> String {
    assert!(n < 960, "{n} is not a Chess960 start position");
    let mut rank: [Option<char>; 8] = [None; 8];

    let (q, r) = (n / 4, n % 4);
    rank[2 * r as usize + 1] = Some('b'); // light-squared bishop
    let (q, r) = (q / 4, q % 4);
    rank[2 * r as usize] = Some('b'); // dark-squared bishop
    let (q, r) = (q / 6, q % 6);
    free_squares(&rank)[r as usize].clone_into_rank(&mut rank, 'q');

    let (n1, n2) = KNIGHT_PLACEMENTS[q as usize];
    let free = free_squares(&rank);
    let (k1, k2) = (free[n1], free[n2]);
    k1.clone_into_rank(&mut rank, 'n');
    k2.clone_into_rank(&mut rank, 'n');

    // Rook, king, rook from left to right, which puts the king between its rooks in every array.
    let free = free_squares(&rank);
    free[0].clone_into_rank(&mut rank, 'r');
    free[1].clone_into_rank(&mut rank, 'k');
    free[2].clone_into_rank(&mut rank, 'r');

    rank.iter()
        .map(|c| c.expect("every square filled"))
        .collect()
}

#[derive(Clone, Copy)]
pub struct FreeSquare(usize);

impl FreeSquare {
    fn clone_into_rank(self, rank: &mut [Option<char>; 8], piece: char) {
        assert!(rank[self.0].is_none(), "square {} already taken", self.0);
        rank[self.0] = Some(piece);
    }
}

fn free_squares(rank: &[Option<char>; 8]) -> Vec<FreeSquare> {
    rank.iter()
        .enumerate()
        .filter(|(_, c)| c.is_none())
        .map(|(i, _)| FreeSquare(i))
        .collect()
}

/// The castling field names each rook by its file, as Shredder notation does.
#[must_use]
pub fn dfrc_start_fen(wid: u32, bid: u32) -> String {
    let white = scharnagl(wid);
    let black = scharnagl(bid);
    let rook_files = |rank: &str| -> Vec<usize> {
        rank.char_indices()
            .filter(|(_, c)| *c == 'r')
            .map(|(i, _)| i)
            .collect()
    };
    let w = rook_files(&white);
    let b = rook_files(&black);
    assert_eq!(w.len(), 2, "array {wid} does not have two rooks");
    assert_eq!(b.len(), 2, "array {bid} does not have two rooks");

    let file_char = |i: usize| (b'a' + u8::try_from(i).expect("file fits")) as char;
    // The kingside rook comes first, as in the corpus and in `to_fen`, so that the text can be
    // compared.
    let rights = format!(
        "{}{}{}{}",
        file_char(w[1]).to_ascii_uppercase(),
        file_char(w[0]).to_ascii_uppercase(),
        file_char(b[1]),
        file_char(b[0]),
    );
    format!(
        "{black}/pppppppp/8/8/8/8/PPPPPPPP/{} w {rights} - 0 1",
        white.to_ascii_uppercase()
    )
}

/// White and Black have the same array in each.
#[must_use]
pub fn all_960_start_fens() -> Vec<String> {
    (0..960).map(|n| dfrc_start_fen(n, n)).collect()
}

/// The board keeps its pieces twice, by square and as bitboards. Both are copied here, because a
/// fault can leave the two disagreeing.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Fingerprint {
    pub mailbox: Vec<Option<String>>,
    pub bitboards: Vec<u64>,
    pub occupied: u64,
    pub key: u64,
    pub shredder_fen: String,
    pub xfen: String,
}

#[must_use]
pub fn fingerprint(board: &Board) -> Fingerprint {
    let mut mailbox = Vec::with_capacity(64);
    for i in 0..64u8 {
        let sq = cadence_core::types::Square::new(i);
        mailbox.push(board.piece_at(sq).map(|p| format!("{p:?}")));
    }
    let mut bitboards = Vec::with_capacity(12);
    for c in [Colour::White, Colour::Black] {
        for pt in [
            PieceType::Pawn,
            PieceType::Knight,
            PieceType::Bishop,
            PieceType::Rook,
            PieceType::Queen,
            PieceType::King,
        ] {
            bitboards.push(board.pieces(c, pt).0);
        }
    }
    Fingerprint {
        mailbox,
        bitboards,
        occupied: board.occupied().0,
        key: board.key(),
        shredder_fen: board.to_fen(FenStyle::Shredder),
        xfen: board.to_fen(FenStyle::XFen),
    }
}

#[must_use]
pub fn legal(board: &Board) -> Vec<Move> {
    generate_legal(board).as_slice().to_vec()
}

/// Where the random games start. They are called walks in the tests.
#[must_use]
pub fn walk_seeds() -> Vec<String> {
    let mut out: Vec<String> = super::standard_positions()
        .into_iter()
        .map(|p| p.fen)
        .collect();
    out.extend(super::dfrc_arrays().into_iter().map(|a| a.fen));
    out
}
