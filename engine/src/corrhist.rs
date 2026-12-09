// SPDX-License-Identifier: GPL-3.0-or-later

//! A static evaluation is wrong in ways that repeat, so the difference is held per pawn structure,
//! per each side's other pieces, per side to move and per pair of moves that reached the position,
//! and offered back to any rule comparing a static score against a bound.

use cadence_core::position::Board;
use cadence_core::{Colour, PieceType};

use crate::conthist::{self, Frame, PIECE_TO};
use crate::score::{self, Score};
use crate::tune::{Tunable, Tunables};

/// Enough that a game's pawn keys rarely collide, small enough to sit in cache beside the history.
const TABLE_SLOTS: usize = 1 << 14;

/// So the weighted mean does not round a small persistent correction away.
pub const GRAIN: i32 = 256;

/// The weighted mean's denominator. An observation moves an entry at most the weight's ceiling,
/// `correction_max_weight`, over this of the distance to itself.
const WEIGHT_UNIT: i32 = 256;

/// Keeps a corrected evaluation off the decided scale, below the mates and the tablebase band. It
/// bounds each table and their sum.
pub const MAX_CORRECTION: Score = 256;
const _: () = assert!(score::MAX_EVAL + MAX_CORRECTION < score::TB_WIN_IN_MAX_PLY);

/// Holds [`fold`]'s products inside an `i32` at any weight up to [`WEIGHT_UNIT`].
const DELTA_CEILING: Score = 4096;
const _: () = assert!(
    (LIMIT as i64 + DELTA_CEILING as i64 * GRAIN as i64) * (WEIGHT_UNIT as i64) < i32::MAX as i64
);

/// The pawn table, then one for each side's other pieces, each with a half per side to move.
const TABLES: usize = 3;

/// The most one table's slot holds, which an update clamps it to.
const LIMIT: i32 = MAX_CORRECTION * GRAIN;

/// The continuation table: an entry per move and the move before it, whose pieces' colours name
/// the side to move.
const PAIRS: usize = PIECE_TO * PIECE_TO;

/// A continuation entry is 16 bits, so its limit is about half a slot's: 127 centipawns.
const PAIR_LIMIT: i32 = i16::MAX as i32;
const _: () = assert!(PAIR_LIMIT < LIMIT);

/// What a position reads the tables by, taken once per node.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CorrectionKeys {
    pub pawn: u64,
    /// Indexed by colour: that side's knights, bishops, rooks, queens and king.
    pub non_pawn: [u64; 2],
    /// The move before the last and the last, as one continuation entry. `None` after a null move
    /// and within two plies of the root.
    pub continuation: Option<u32>,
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
            continuation: None,
        }
    }

    /// The board's keys with the two moves that reached it, read from the path's frames.
    #[must_use]
    pub fn on_path(board: &Board, frames: &[Frame], ply: usize) -> CorrectionKeys {
        CorrectionKeys {
            continuation: pair(frames, ply),
            ..CorrectionKeys::of(board)
        }
    }
}

/// Below `PAIRS` for any two frames, each below `PIECE_TO`.
fn pair(frames: &[Frame], ply: usize) -> Option<u32> {
    let before = conthist::context(frames, ply, 2)?;
    let last = conthist::context(frames, ply, 1)?;
    Some(u32::from(before) * PIECE_TO as u32 + u32::from(last))
}

/// Read from the piece sets rather than kept move by move. Each multiply spreads its low bits
/// upward and the rotation brings them back down, where the index reads them.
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

/// Per `Search`, not shared between threads, which keeps a node count a function of the code. The
/// continuation entries take 1,179,648 bytes, as the continuation history does.
pub struct CorrectionHistory {
    slots: Box<[i32]>,
    pairs: Box<[i16]>,
}

impl CorrectionHistory {
    #[must_use]
    pub fn new() -> CorrectionHistory {
        CorrectionHistory {
            slots: vec![0; TABLES * 2 * TABLE_SLOTS].into_boxed_slice(),
            pairs: vec![0; PAIRS].into_boxed_slice(),
        }
    }

    pub fn clear(&mut self) {
        self.slots.fill(0);
        self.pairs.fill(0);
    }

    /// For the gates: whether every entry reads as a new table's.
    #[cfg(feature = "counters")]
    #[must_use]
    pub fn is_clear(&self) -> bool {
        self.slots.iter().all(|&v| v == 0) && self.pairs.iter().all(|&v| v == 0)
    }

    /// For the gates: the correction a position reads, from its own keys and side to move.
    #[cfg(feature = "counters")]
    #[must_use]
    pub fn correction_at(&self, board: &Board) -> Score {
        self.correction(&CorrectionKeys::of(board), board.side_to_move())
    }

    /// For the gates: an update at a position, from its own keys and side to move.
    #[cfg(feature = "counters")]
    pub fn update_at(&mut self, tunables: &Tunables, board: &Board, delta: Score, depth: u32) {
        self.update(
            tunables,
            &CorrectionKeys::of(board),
            board.side_to_move(),
            delta,
            depth,
        );
    }

    /// The tables' sum, so a structure seen before still corrects a new set of pieces in part.
    #[must_use]
    pub fn correction(&self, keys: &CorrectionKeys, side: Colour) -> Score {
        let pair = keys
            .continuation
            .map_or(0, |p| i32::from(self.pairs[p as usize]));
        read(
            Self::indices(keys, side)
                .iter()
                .map(|&i| self.slots[i])
                .sum::<i32>()
                + pair,
        )
    }

    /// A deeper search is a better opinion, so it moves each table's entry further, up to the
    /// weight ceiling.
    pub fn update(
        &mut self,
        tunables: &Tunables,
        keys: &CorrectionKeys,
        side: Colour,
        delta: Score,
        depth: u32,
    ) {
        for i in Self::indices(keys, side) {
            self.slots[i] = fold(tunables, self.slots[i], delta, depth, LIMIT);
        }
        if let Some(p) = keys.continuation {
            let entry = &mut self.pairs[p as usize];
            // The fold's limit holds the entry within 16 bits, so the narrowing loses nothing.
            *entry = i16::try_from(fold(tunables, i32::from(*entry), delta, depth, PAIR_LIMIT))
                .unwrap_or(0);
        }
    }

    fn indices(keys: &CorrectionKeys, side: Colour) -> [usize; TABLES] {
        [
            Self::index(0, keys.pawn, side),
            Self::index(1, keys.non_pawn[0], side),
            Self::index(2, keys.non_pawn[1], side),
        ]
    }

    /// Separate halves per side: the evaluation corrected is already relative to the side to move.
    fn index(table: usize, key: u64, side: Colour) -> usize {
        (table * 2 + side.index()) * TABLE_SLOTS + (key % TABLE_SLOTS as u64) as usize
    }
}

impl Default for CorrectionHistory {
    fn default() -> CorrectionHistory {
        CorrectionHistory::new()
    }
}

/// A weighted mean of the slot and the delta, whose weight grows with depth up to the ceiling.
fn fold(tunables: &Tunables, slot: i32, delta: Score, depth: u32, limit: i32) -> i32 {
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
    next.clamp(-limit, limit)
}

fn read(sum: i32) -> Score {
    (sum / GRAIN).clamp(-MAX_CORRECTION, MAX_CORRECTION)
}

#[cfg(kani)]
mod proofs {
    use super::*;

    /// Any sum of three slots and a continuation entry reads within `MAX_CORRECTION`, too little to
    /// make an evaluation decisive.
    #[kani::proof]
    fn a_corrected_evaluation_is_never_decisive() {
        let slot = || {
            let v: i32 = kani::any();
            kani::assume((-LIMIT..=LIMIT).contains(&v));
            v
        };
        let pair = i32::from(kani::any::<i16>());
        let correction = read(slot() + slot() + slot() + pair);
        assert!(correction.abs() <= MAX_CORRECTION);
        let eval: Score = kani::any();
        kani::assume(eval > -score::MAX_EVAL && eval < score::MAX_EVAL);
        assert!(!score::is_decisive(eval + correction));
    }

    /// An update keeps its slot within the limit, for any delta and depth.
    #[kani::proof]
    fn an_update_keeps_its_slot_in_bounds() {
        let mut tunables = Tunables::DEFAULT;
        for which in [Tunable::CorrectionMaxWeight, Tunable::CorrectionMaxDelta] {
            crate::tune::PARAMS[which as usize].set(&mut tunables, kani::any());
        }
        let slot: i32 = kani::any();
        kani::assume((-LIMIT..=LIMIT).contains(&slot));
        let next = fold(&tunables, slot, kani::any(), kani::any(), LIMIT);
        assert!((-LIMIT..=LIMIT).contains(&next));
    }

    /// A continuation entry's update stays within 16 bits, so its narrowing is lossless.
    #[kani::proof]
    fn a_continuation_update_narrows_without_loss() {
        let mut tunables = Tunables::DEFAULT;
        for which in [Tunable::CorrectionMaxWeight, Tunable::CorrectionMaxDelta] {
            crate::tune::PARAMS[which as usize].set(&mut tunables, kani::any());
        }
        let entry = i32::from(kani::any::<i16>());
        let next = fold(&tunables, entry, kani::any(), kani::any(), PAIR_LIMIT);
        assert!(i16::try_from(next).is_ok());
    }

    /// Any two frames below `PIECE_TO` index an entry of the continuation table.
    #[kani::proof]
    fn every_pair_of_frames_indexes_an_entry() {
        let (before, last): (u16, u16) = (kani::any(), kani::any());
        kani::assume(usize::from(before) < PIECE_TO && usize::from(last) < PIECE_TO);
        let frames = [Some(before), Some(last)];
        let p = pair(&frames, 2).expect("both frames are present");
        assert!((p as usize) < PAIRS);
    }

    /// Every table, key and side index a slot of the tables.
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
