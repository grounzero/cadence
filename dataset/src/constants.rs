// SPDX-License-Identifier: GPL-3.0-or-later

//! The settings that shape every self-play game and choose its positions, kept in one place so that
//! the writer, `verify` and the converter cannot disagree. Where the engine has a constant of its
//! own for one, it takes the value from here.

/// How many nodes the search spends on each move. It is a constant and not an option, so that a
/// chunk's header names everything that shaped its games, and `verify` refuses data made with
/// another number.
pub const NODES: u64 = 5_000;

/// The size of the transposition table, which is cleared at the start of every game.
pub const HASH_MB: usize = 16;

/// An even number gives each side as many and leaves White to move.
pub const RANDOM_MOVES: usize = 8;

/// Kept apart from [`NODES`], so that changing that number still gives the same starts.
pub const SCREEN_NODES: u64 = 5_000;

/// A start is refused if its score is further from 0 than this. The aim is to remove lopsided
/// starts, not to keep every start level.
pub const WINDOW: i32 = 200;

/// The first ply whose position may be used for training. The random plies come before ply 0,
/// because a record keeps them apart from its moves.
pub const FIRST_PLY: usize = 8;

pub const LAST_PLY: usize = 240;

/// A score at least this far from 0 is a mate. The engine will not compile unless this equals its
/// own `MATE_IN_MAX_PLY`.
pub const MATE_BOUND: i16 = 31_744;

/// A score at least this far from 0 is a mate or a tablebase result. The engine will not compile
/// unless this equals its own `TB_WIN_IN_MAX_PLY`.
pub const DECIDED_BOUND: i16 = 31_487;
