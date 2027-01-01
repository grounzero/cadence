// SPDX-License-Identifier: GPL-3.0-or-later

//! A static evaluation is wrong in ways that repeat, so the average error is kept for each pawn
//! structure and for each side's other pieces, separately for each side to move. The search adds it
//! to the evaluation before comparing that with a bound.

use cadence_core::position::Board;
use cadence_core::{Colour, PieceType};

use crate::score;
use crate::tune::{Tunable, Tunables};

/// Large enough that the pawn structures of one game rarely share a slot, and small enough to stay
/// in cache beside the history.
const TABLE_SLOTS: usize = 1 << 14;

/// A slot holds this many units for each point of evaluation, so that the weighted mean does not
/// round a small, steady correction away.
pub const GRAIN: i32 = 256;

/// A weight is a fraction of this. The tunable `correction_max_weight` caps the weight of one
/// update, so one result moves a slot at most that fraction of the way to it.
const WEIGHT_UNIT: i32 = 256;

/// Small enough that a corrected evaluation can never be read as a mate or a tablebase score, which
/// the assertion below checks. It bounds each table's slots and also the sum of the three.
pub const MAX_CORRECTION: i32 = 256;
const _: () = assert!(
    score::value(score::MAX_EVAL) + MAX_CORRECTION < score::value(score::TB_WIN_IN_MAX_PLY)
);

/// Keeps the products in [`fold`] inside an `i32` at any weight up to [`WEIGHT_UNIT`].
const DELTA_CEILING: i32 = 4096;
const _: () = assert!(
    (LIMIT as i64 + DELTA_CEILING as i64 * GRAIN as i64) * (WEIGHT_UNIT as i64) < i32::MAX as i64
);

/// One table for the pawns and one for each side's other pieces.
const TABLES: usize = 3;

/// The most one slot may hold.
const LIMIT: i32 = MAX_CORRECTION * GRAIN;

/// Worked out once at a node and passed along, because [`CorrectionKeys::of`] hashes every piece
/// set but the pawns'.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CorrectionKeys {
    pub pawn: u64,
    /// Indexed by colour. The king counts among a side's other pieces.
    pub non_pawn: [u64; 2],
}

impl CorrectionKeys {
    #[must_use]
    pub fn of(board: &Board) -> CorrectionKeys {
        let mut non_pawn = [0; 2];
        for colour in Colour::ALL {
            non_pawn[colour.index()] = non_pawn_key(board, colour);
        }
        CorrectionKeys {
            pawn: board.pawn_key(),
            non_pawn,
        }
    }
}

/// A multiply only carries bits upward, so the rotation brings them back down to where the index is
/// read from.
fn non_pawn_key(board: &Board, colour: Colour) -> u64 {
    const MIX: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut key = 0_u64;
    for piece in [
        PieceType::Knight,
        PieceType::Bishop,
        PieceType::Rook,
        PieceType::Queen,
        PieceType::King,
    ] {
        key = (key ^ board.pieces(colour, piece).0)
            .wrapping_mul(MIX)
            .rotate_left(32);
    }
    key ^ (key >> 29)
}

/// Each search has its own and shares it with no other thread, which keeps the node count dependent
/// on the code alone.
pub struct CorrectionHistory {
    slots: Box<[i32]>,
}

impl CorrectionHistory {
    #[must_use]
    pub fn new() -> CorrectionHistory {
        CorrectionHistory {
            slots: vec![0; TABLES * 2 * TABLE_SLOTS].into_boxed_slice(),
        }
    }

    pub fn clear(&mut self) {
        self.slots.fill(0);
    }

    #[cfg(feature = "counters")]
    #[must_use]
    pub fn is_clear(&self) -> bool {
        self.slots.iter().all(|&v| v == 0)
    }

    #[cfg(feature = "counters")]
    #[must_use]
    pub fn correction_at(&self, board: &Board) -> i32 {
        self.correction(&CorrectionKeys::of(board), board.side_to_move())
    }

    #[cfg(feature = "counters")]
    pub fn update_at(&mut self, tunables: &Tunables, board: &Board, delta: i32, depth: u32) {
        self.update(
            tunables,
            &CorrectionKeys::of(board),
            board.side_to_move(),
            delta,
            depth,
        );
    }

    /// The three tables are added, so a pawn structure seen before still gives part of a correction
    /// when the other pieces are new.
    #[must_use]
    pub fn correction(&self, keys: &CorrectionKeys, side: Colour) -> i32 {
        read(
            Self::indices(keys, side)
                .iter()
                .map(|&i| self.slots[i])
                .sum(),
        )
    }

    /// A deeper search is better evidence, so it moves each slot further, up to the cap on its
    /// weight.
    pub fn update(
        &mut self,
        tunables: &Tunables,
        keys: &CorrectionKeys,
        side: Colour,
        delta: i32,
        depth: u32,
    ) {
        for i in Self::indices(keys, side) {
            self.slots[i] = fold(tunables, self.slots[i], delta, depth);
        }
    }

    fn indices(keys: &CorrectionKeys, side: Colour) -> [usize; TABLES] {
        [
            Self::index(0, keys.pawn, side),
            Self::index(1, keys.non_pawn[0], side),
            Self::index(2, keys.non_pawn[1], side),
        ]
    }

    /// Each side to move has its own half of a table, because the evaluation being corrected is
    /// from that side's point of view.
    fn index(table: usize, key: u64, side: Colour) -> usize {
        (table * 2 + side.index()) * TABLE_SLOTS + (key % TABLE_SLOTS as u64) as usize
    }
}

impl Default for CorrectionHistory {
    fn default() -> CorrectionHistory {
        CorrectionHistory::new()
    }
}

/// A weighted mean of the old slot and `delta`, so older results fade as new ones arrive.
fn fold(tunables: &Tunables, slot: i32, delta: i32, depth: u32) -> i32 {
    let widest = tunables
        .get(Tunable::CorrectionMaxDelta)
        .clamp(0, DELTA_CEILING);
    let delta = delta.clamp(-widest, widest);
    let ceiling = tunables
        .get(Tunable::CorrectionMaxWeight)
        .clamp(1, WEIGHT_UNIT);
    let weight = i32::try_from(depth)
        .unwrap_or(ceiling)
        .saturating_add(1)
        .min(ceiling);
    let next = (slot * (WEIGHT_UNIT - weight) + delta * GRAIN * weight) / WEIGHT_UNIT;
    next.clamp(-LIMIT, LIMIT)
}

fn read(sum: i32) -> i32 {
    (sum / GRAIN).clamp(-MAX_CORRECTION, MAX_CORRECTION)
}

#[cfg(kani)]
mod proofs {
    use super::*;

    /// No three slots can add up to a correction that turns an evaluation into a mate or a
    /// tablebase score.
    /// The tests leave this to the proof.
    #[kani::proof]
    fn a_corrected_evaluation_is_never_decisive() {
        let slot = || {
            let v: i32 = kani::any();
            kani::assume((-LIMIT..=LIMIT).contains(&v));
            v
        };
        let correction = read(slot() + slot() + slot());
        assert!(correction.abs() <= MAX_CORRECTION);
        let eval: score::Score = kani::any();
        kani::assume(eval > -score::MAX_EVAL && eval < score::MAX_EVAL);
        assert!(!score::is_decisive(score::corrected_by(eval, correction)));
    }

    #[kani::proof]
    fn an_update_keeps_its_slot_in_bounds() {
        let mut tunables = Tunables::DEFAULT;
        for which in [Tunable::CorrectionMaxWeight, Tunable::CorrectionMaxDelta] {
            crate::tune::PARAMS[which as usize].set(&mut tunables, kani::any());
        }
        let slot: i32 = kani::any();
        kani::assume((-LIMIT..=LIMIT).contains(&slot));
        let next = fold(&tunables, slot, kani::any(), kani::any());
        assert!((-LIMIT..=LIMIT).contains(&next));
    }

    #[kani::proof]
    fn every_key_indexes_a_slot() {
        let side = if kani::any() {
            Colour::White
        } else {
            Colour::Black
        };
        let table: usize = kani::any();
        kani::assume(table < TABLES);
        assert!(CorrectionHistory::index(table, kani::any(), side) < TABLES * 2 * TABLE_SLOTS);
    }
}
