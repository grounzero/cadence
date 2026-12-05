// SPDX-License-Identifier: GPL-3.0-or-later

//! The pawn-structure terms and the cache that keeps them, since they change only when a pawn moves.

use cadence_core::position::Board;
use cadence_core::{Bitboard, Colour, PieceType, attacks};

use super::{CONNECTED, DOUBLED, ISOLATED, PASSED, Sink, Sum};

/// Ahead on its own file and both neighbours: a pawn is passed if no enemy pawn stands there.
pub(super) static PASSED_MASKS: [[Bitboard; 64]; 2] = passed_masks();

const fn passed_masks() -> [[Bitboard; 64]; 2] {
    let mut out = [[Bitboard(0); 64]; 2];
    let mut sq = 0;
    while sq < 64 {
        let (file, rank) = (sq % 8, sq / 8);
        let mut bits = [0u64; 2];
        let mut f = if file > 0 { file - 1 } else { 0 };
        while f <= file + 1 && f < 8 {
            let mut r = 0;
            while r < 8 {
                if r > rank {
                    bits[0] |= 1 << (8 * r + f);
                }
                if r < rank {
                    bits[1] |= 1 << (8 * r + f);
                }
                r += 1;
            }
            f += 1;
        }
        out[0][sq] = Bitboard(bits[0]);
        out[1][sq] = Bitboard(bits[1]);
        sq += 1;
    }
    out
}

const ADJACENT_FILES: [Bitboard; 8] = {
    let mut out = [Bitboard(0); 8];
    let mut f = 0;
    while f < 8 {
        let file = Bitboard::FILE_A.0 << f;
        out[f] =
            Bitboard(((file << 1) & !Bitboard::FILE_A.0) | ((file >> 1) & !Bitboard::FILE_H.0));
        f += 1;
    }
    out
};

/// Reads the two pawn sets and nothing else, which is what lets [`PawnCache`] hold it.
#[inline(always)]
pub(super) fn pawn_terms<S: Sink>(board: &Board, sink: &mut S) {
    pawn_structure(board, Colour::White, 1, sink);
    pawn_structure(board, Colour::Black, -1, sink);
}

/// `sign` is one for White, minus one for Black.
#[inline(always)]
fn pawn_structure<S: Sink>(board: &Board, colour: Colour, sign: i32, sink: &mut S) {
    let own = board.pieces(colour, PieceType::Pawn);
    let enemy = board.pieces(colour.flip(), PieceType::Pawn);
    let beside = own.east() | own.west();
    for sq in own {
        let f = sq.file().index();
        if (PASSED_MASKS[colour.index()][sq.index()] & enemy).is_empty() {
            let rank = match colour {
                Colour::White => sq.index() / 8,
                Colour::Black => 7 - sq.index() / 8,
            };
            sink.add(PASSED + rank - 1, sign);
        }
        if (ADJACENT_FILES[f] & own).is_empty() {
            sink.add(ISOLATED, sign);
        }
        if (attacks::pawn_attacks(colour.flip(), sq) & own).any() || beside.contains(sq) {
            sink.add(CONNECTED, sign);
        }
    }
    for f in 0..8 {
        let on_file = (own & Bitboard(Bitboard::FILE_A.0 << f)).count();
        if on_file > 1 {
            sink.add(DOUBLED, sign * (i32::try_from(on_file).unwrap_or(8) - 1));
        }
    }
}

/// A power of two, so the pawn key's low bits are the index; 96 KiB.
pub const PAWN_CACHE_ENTRIES: usize = 4096;

/// An empty entry holds no pawns and sums of zero, which is the true value of a pawnless position.
#[derive(Clone, Copy)]
struct PawnEntry {
    white: u64,
    black: u64,
    mg: i32,
    eg: i32,
}

/// Indexed by the pawn key and verified by both pawn sets, so a key collision costs a miss and
/// never a value. One per `Search`, so one per thread, and empty with each.
pub struct PawnCache {
    entries: Box<[PawnEntry; PAWN_CACHE_ENTRIES]>,
    #[cfg(feature = "counters")]
    probes: u64,
    #[cfg(feature = "counters")]
    hits: u64,
}

impl PawnCache {
    const EMPTY: PawnEntry = PawnEntry {
        white: 0,
        black: 0,
        mg: 0,
        eg: 0,
    };

    #[must_use]
    pub fn new() -> PawnCache {
        let entries = vec![Self::EMPTY; PAWN_CACHE_ENTRIES].into_boxed_slice();
        PawnCache {
            entries: entries.try_into().unwrap_or_else(|_| unreachable!()),
            #[cfg(feature = "counters")]
            probes: 0,
            #[cfg(feature = "counters")]
            hits: 0,
        }
    }

    /// The midgame and endgame sums of both sides' pawn structure, from White's point of view.
    #[inline(always)]
    pub(super) fn sums(&mut self, board: &Board) -> (i32, i32) {
        let white = board.pieces(Colour::White, PieceType::Pawn).0;
        let black = board.pieces(Colour::Black, PieceType::Pawn).0;
        #[cfg(feature = "counters")]
        {
            self.probes += 1;
        }
        let entry = &mut self.entries[board.pawn_key() as usize % PAWN_CACHE_ENTRIES];
        if entry.white == white && entry.black == black {
            #[cfg(feature = "counters")]
            {
                self.hits += 1;
            }
            return (entry.mg, entry.eg);
        }
        let mut sum = Sum { mg: 0, eg: 0 };
        pawn_terms(board, &mut sum);
        *entry = PawnEntry {
            white,
            black,
            mg: sum.mg,
            eg: sum.eg,
        };
        (sum.mg, sum.eg)
    }

    /// Lookups since the cache was built, kept only by the `counters` feature.
    #[cfg(feature = "counters")]
    #[must_use]
    pub fn probes(&self) -> u64 {
        self.probes
    }

    #[cfg(feature = "counters")]
    #[must_use]
    pub fn hits(&self) -> u64 {
        self.hits
    }
}

impl Default for PawnCache {
    fn default() -> PawnCache {
        PawnCache::new()
    }
}

#[cfg(test)]
mod tests {
    use cadence_core::position::Board;
    use cadence_core::{Colour, PieceType};

    use super::{PAWN_CACHE_ENTRIES, PawnCache, PawnEntry};
    use crate::eval::{evaluate, evaluate_cached};

    /// Each plant matches one side's pawns at the position's own index, with sums no structure
    /// has, so a lookup that checked one set or the key alone would take them.
    #[test]
    fn a_planted_entry_at_the_positions_index_is_missed_and_replaced() {
        let board = Board::from_fen("4k3/pp3ppp/8/8/8/8/PPP2PPP/4K3 w - - 0 1").unwrap();
        let white = board.pieces(Colour::White, PieceType::Pawn).0;
        let black = board.pieces(Colour::Black, PieceType::Pawn).0;
        let index = board.pawn_key() as usize % PAWN_CACHE_ENTRIES;
        let mut cache = PawnCache::new();
        for (w, b) in [(white, black ^ 1 << 47), (white ^ 1 << 16, black)] {
            cache.entries[index] = PawnEntry {
                white: w,
                black: b,
                mg: 10_000,
                eg: -10_000,
            };
            assert_eq!(evaluate_cached(&board, &mut cache), evaluate(&board));
            let entry = cache.entries[index];
            assert_eq!((entry.white, entry.black), (white, black), "not replaced");
            assert_eq!(evaluate_cached(&board, &mut cache), evaluate(&board));
        }
        assert_eq!((cache.probes(), cache.hits()), (4, 2));
    }
}
