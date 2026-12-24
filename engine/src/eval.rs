// SPDX-License-Identifier: GPL-3.0-or-later

//! The handcrafted evaluation, which scores a position where there is no net. It uses integers
//! only, and its tables are written from White's side and flipped for Black, so a position and its
//! mirror get the same score for the side to move.

use cadence_core::position::Board;
use cadence_core::{Bitboard, Colour, FenStyle, PieceType, attacks};

use crate::score::{self, Score};

mod pawns;
mod weights;

use pawns::{PASSED_MASKS, pawn_terms};
pub use pawns::{PAWN_CACHE_ENTRIES, PawnCache};
pub use weights::{
    ATTACKERS, ATTACKERS_LEN, CONNECTED, DOUBLED, ISOLATED, MATERIAL, MOBILITY, MOBILITY_LEN,
    MOBILITY_OFFSET, PASSED, PST, Pair, SHIELD, SHIELD_LEN, WEIGHT_COUNT, WEIGHTS, weight_name,
};

/// The phase at the start of a game, which falls to zero in a pawn ending. The evaluation is a
/// blend of a middlegame and an endgame score, weighted by the phase.
pub const PHASE_MAX: i32 = 24;

const PHASE_WEIGHT: [i32; 6] = [0, 1, 1, 2, 4, 0];
const _: () = assert!(
    2 * (2 * PHASE_WEIGHT[1] + 2 * PHASE_WEIGHT[2] + 2 * PHASE_WEIGHT[3] + PHASE_WEIGHT[4])
        == PHASE_MAX
);

#[must_use]
pub fn phase(board: &Board) -> i32 {
    let mut phase = 0;
    for pt in PieceType::ALL {
        let n = board.by_type(pt).count();
        phase += PHASE_WEIGHT[pt.index()] * i32::try_from(n).unwrap_or(i32::MAX / 8);
    }
    phase.min(PHASE_MAX)
}

/// Where the evaluation sends each term it finds. [`evaluate`] and [`trace`] walk the board in the
/// same function and differ only in their sink, so a trace always lists the terms the score was
/// made from.
pub trait Sink {
    /// `count` is negative for Black.
    fn add(&mut self, index: usize, count: i32);
}

struct Sum {
    mg: i32,
    eg: i32,
}

impl Sink for Sum {
    #[inline(always)]
    fn add(&mut self, index: usize, count: i32) {
        let w = WEIGHTS[index];
        self.mg += count * w.mg;
        self.eg += count * w.eg;
    }
}

/// Multiplying these coefficients by [`WEIGHTS`], adding them up and blending the two sums by
/// `phase` gives the evaluation before it is clamped.
#[derive(Clone, Debug)]
pub struct Trace {
    pub coefficients: [i32; WEIGHT_COUNT],
    pub phase: i32,
}

impl Sink for Trace {
    #[inline]
    fn add(&mut self, index: usize, count: i32) {
        self.coefficients[index] += count;
    }
}

/// Returns the phase. `pawns` must add the pawn terms of both sides, worked out or read from a
/// cache.
#[inline(always)]
fn terms<S: Sink>(board: &Board, sink: &mut S, pawns: impl FnOnce(&mut S)) -> i32 {
    let mut phase = 0;
    for pt in PieceType::ALL {
        let i = pt.index();
        for sq in board.pieces(Colour::White, pt) {
            sink.add(MATERIAL + i, 1);
            sink.add(PST + 64 * i + sq.index(), 1);
            phase += PHASE_WEIGHT[i];
        }
        for sq in board.pieces(Colour::Black, pt) {
            sink.add(MATERIAL + i, -1);
            sink.add(PST + 64 * i + sq.flip_vertical().index(), -1);
            phase += PHASE_WEIGHT[i];
        }
    }
    pawns(sink);
    piece_terms(board, Colour::White, 1, sink);
    piece_terms(board, Colour::Black, -1, sink);
    shield(board, Colour::White, 1, sink);
    shield(board, Colour::Black, -1, sink);
    phase.min(PHASE_MAX)
}

/// Each piece's attacks are looked up once here and shared by the terms that need them. `visit`
/// gets the whole set, because each term leaves out different squares.
#[inline(always)]
fn piece_attacks(board: &Board, colour: Colour, mut visit: impl FnMut(PieceType, Bitboard)) {
    let occupied = board.occupied();
    for pt in [
        PieceType::Knight,
        PieceType::Bishop,
        PieceType::Rook,
        PieceType::Queen,
    ] {
        for sq in board.pieces(colour, pt) {
            let reach = match pt {
                PieceType::Knight => attacks::knight_attacks(sq),
                PieceType::Bishop => attacks::bishop_attacks(sq, occupied),
                PieceType::Rook => attacks::rook_attacks(sq, occupied),
                _ => attacks::queen_attacks(sq, occupied),
            };
            visit(pt, reach);
        }
    }
}

/// Mobility counts the squares a piece attacks, but not those its own side holds or an enemy pawn
/// attacks, because it could not usefully go there. The attack term counts the pieces that reach
/// any square near the enemy king.
#[inline(always)]
fn piece_terms<S: Sink>(board: &Board, colour: Colour, sign: i32, sink: &mut S) {
    let enemy = colour.flip();
    let enemy_pawns = board.pieces(enemy, PieceType::Pawn);
    let area = !board.by_colour(colour) & !attacks::pawn_attacks_bb(enemy, enemy_pawns);
    let zone = KING_ZONES[enemy.index()][board.king_square(enemy).index()];
    let mut attackers = 0;
    piece_attacks(board, colour, |pt, reach| {
        let table = MOBILITY + MOBILITY_OFFSET[pt.index()];
        sink.add(table + (reach & area).count() as usize, sign);
        attackers += usize::from((reach & zone).any());
    });
    sink.add(ATTACKERS + attackers.min(ATTACKERS_LEN - 1), sign);
}

/// The king's square and those around it and, for a king on its own first two ranks, the squares
/// one rank further ahead.
static KING_ZONES: [[Bitboard; 64]; 2] = king_zones();

const fn king_zones() -> [[Bitboard; 64]; 2] {
    let mut out = [[Bitboard(0); 64]; 2];
    let mut sq = 0;
    while sq < 64 {
        let (file, rank) = (sq % 8, sq / 8);
        let (low, high) = (
            if file > 0 { file - 1 } else { 0 },
            if file < 7 { file + 1 } else { 7 },
        );
        let mut around = 0u64;
        let mut r = if rank > 0 { rank - 1 } else { 0 };
        while r <= rank + 1 && r < 8 {
            let mut f = low;
            while f <= high {
                around |= 1 << (8 * r + f);
                f += 1;
            }
            r += 1;
        }
        let fronts = [
            if rank <= 1 { Some(rank + 2) } else { None },
            if rank >= 6 { Some(rank - 2) } else { None },
        ];
        let mut colour = 0;
        while colour < 2 {
            let mut bits = around;
            if let Some(front) = fronts[colour] {
                let mut f = low;
                while f <= high {
                    bits |= 1 << (8 * front + f);
                    f += 1;
                }
            }
            out[colour][sq] = Bitboard(bits);
            colour += 1;
        }
        sq += 1;
    }
    out
}

#[inline(always)]
fn shield<S: Sink>(board: &Board, colour: Colour, sign: i32, sink: &mut S) {
    let king = board.king_square(colour);
    let ahead = PASSED_MASKS[colour.index()][king.index()];
    let count = (board.pieces(colour, PieceType::Pawn) & ahead).count() as usize;
    sink.add(SHIELD + count.min(SHIELD_LEN - 1), sign);
}

/// From the side to move's point of view, and always strictly between `-MAX_EVAL` and `MAX_EVAL`.
#[must_use]
pub fn evaluate(board: &Board) -> Score {
    let mut sum = Sum { mg: 0, eg: 0 };
    let phase = terms(board, &mut sum, |s| pawn_terms(board, s));
    blend(board, &sum, phase)
}

/// The same score as [`evaluate`], with the pawn terms taken from `cache` where it holds them. A
/// debug build checks each score against `evaluate`, so every test that searches with this
/// evaluation also tests the cache.
#[must_use]
pub fn evaluate_cached(board: &Board, cache: &mut PawnCache) -> Score {
    let mut sum = Sum { mg: 0, eg: 0 };
    let phase = terms(board, &mut sum, |s| {
        let (mg, eg) = cache.sums(board);
        s.mg += mg;
        s.eg += eg;
    });
    let score = blend(board, &sum, phase);
    debug_assert_eq!(
        score,
        evaluate(board),
        "{}",
        board.to_fen(FenStyle::Shredder)
    );
    score
}

/// From White's point of view.
#[inline(always)]
fn blend_white(mg: i32, eg: i32, phase: i32) -> Score {
    // This division rounds toward zero, so negating both sums negates the result exactly, and a
    // position and its mirror get exactly opposite scores.
    let white = (mg * phase + eg * (PHASE_MAX - phase)) / PHASE_MAX;
    // No position `from_fen` accepts comes near the bound with these weights. The clamp keeps any
    // other weights from giving a score that would be read as a mate.
    score::evaluation(white)
}

#[inline(always)]
fn blend(board: &Board, sum: &Sum, phase: i32) -> Score {
    let white = blend_white(sum.mg, sum.eg, phase);
    match board.side_to_move() {
        Colour::White => white,
        Colour::Black => -white,
    }
}

/// From White's point of view, whichever side is to move. The search never calls it.
#[must_use]
pub fn trace(board: &Board) -> Trace {
    let mut t = Trace {
        coefficients: [0; WEIGHT_COUNT],
        phase: 0,
    };
    t.phase = terms(board, &mut t, |s| pawn_terms(board, s));
    t
}

#[cfg(kani)]
mod proofs {
    use super::*;
    use crate::score::MAX_EVAL;

    /// For any sums too small to overflow the blend, the score stays in the evaluation's range and
    /// swapping the colours negates it exactly.
    #[kani::proof]
    fn a_blend_stays_on_the_evaluation_scale() {
        let (mg, eg, phase): (i32, i32, i32) = (kani::any(), kani::any(), kani::any());
        kani::assume((0..=PHASE_MAX).contains(&phase));
        let bound = i32::MAX / PHASE_MAX;
        kani::assume((-bound..=bound).contains(&mg) && (-bound..=bound).contains(&eg));
        let white = blend_white(mg, eg, phase);
        assert!(white > -MAX_EVAL && white < MAX_EVAL);
        assert!(blend_white(-mg, -eg, phase) == -white);
    }
}

#[cfg(test)]
mod tests {
    use cadence_core::position::Board;

    use crate::score::{self, MAX_EVAL};

    use super::{PHASE_MAX, Sum, blend};

    /// No position `from_fen` accepts reaches the bound, so the test blends sums that do.
    #[test]
    fn a_sum_past_the_bound_is_clamped_inside_it() {
        let white = Board::from_fen("4k3/8/8/8/8/8/8/4K3 w - - 0 1").unwrap();
        let black = Board::from_fen("4k3/8/8/8/8/8/8/4K3 b - - 0 1").unwrap();
        for value in [40_000, 1_000_000] {
            let up = Sum {
                mg: value,
                eg: value,
            };
            let down = Sum {
                mg: -value,
                eg: -value,
            };
            for phase in [0, PHASE_MAX / 2, PHASE_MAX] {
                assert_eq!(blend(&white, &up, phase), score::below(MAX_EVAL));
                assert_eq!(blend(&white, &down, phase), -(score::below(MAX_EVAL)));
                assert_eq!(blend(&black, &up, phase), -(score::below(MAX_EVAL)));
                assert_eq!(blend(&black, &down, phase), score::below(MAX_EVAL));
            }
        }
    }
}
