// SPDX-License-Identifier: GPL-3.0-or-later

//! Ranks the root's moves by the result the endgame tables give each one, with the fifty-move rule
//! taken into account.

use cadence_core::Move;
use shakmaty_syzygy::{AmbiguousWdl, Dtz, MaybeRounded};

use crate::score::{DRAW, Score, is_mate, tb_loss_in, tb_win_in};

/// A root move's result for the side that plays it. The order of the variants matters, because the
/// highest rank is the best move.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    Loss,
    /// A loss that the fifty-move rule may turn into a draw: the table cannot say which.
    MaybeLoss,
    /// A loss that the fifty-move rule turns into a draw.
    BlessedLoss,
    Draw,
    /// A win that the fifty-move rule turns into a draw.
    CursedWin,
    /// A win that the fifty-move rule may turn into a draw: the table cannot say which.
    MaybeWin,
    Win,
}

impl Rank {
    /// The score to print for a root of this rank. It is the table's result, unless the search has
    /// found a mate for the side the table says wins, which tells the user more.
    #[must_use]
    pub fn reported(self, searched: Score) -> Score {
        match self {
            Rank::Win if is_mate(searched) && searched > DRAW => searched,
            Rank::Win => tb_win_in(1),
            Rank::Loss if is_mate(searched) && searched < DRAW => searched,
            Rank::Loss => tb_loss_in(1),
            // The table cannot say whether the fifty-move draw comes first, so the search's own
            // score is printed.
            Rank::MaybeWin | Rank::MaybeLoss => searched,
            Rank::CursedWin | Rank::Draw | Rank::BlessedLoss => DRAW,
        }
    }

    /// The rank of a move, from the position it leads to. `found` is the distance to zeroing there,
    /// for the side to move, and `counter` is the fifty-move count there.
    #[must_use]
    pub fn from_distance(found: MaybeRounded<Dtz>, counter: u32) -> Rank {
        let (Dtz(plies), rounded) = match found {
            MaybeRounded::Rounded(d) => (d, true),
            MaybeRounded::Precise(d) => (d, false),
        };
        let to_move_wins = plies > 0;
        let total = plies.unsigned_abs().saturating_add(counter);
        // A rounded distance may really be one ply longer, so one that ends exactly on the
        // hundredth half-move could be either result. The crate says that none does right after the
        // count is zeroed, but this does not rely on it.
        Rank::own(match total {
            _ if plies == 0 => AmbiguousWdl::Draw,
            100 if rounded && to_move_wins => AmbiguousWdl::MaybeWin,
            100 if rounded => AmbiguousWdl::MaybeLoss,
            t if t <= 100 && to_move_wins => AmbiguousWdl::Win,
            t if t <= 100 => AmbiguousWdl::Loss,
            _ if to_move_wins => AmbiguousWdl::CursedWin,
            _ => AmbiguousWdl::BlessedLoss,
        })
        .reversed()
    }

    /// As [`Rank::from_distance`], when only the result is known. That result assumes a fifty-move
    /// count of zero, so at any other count a win or a loss is not certain.
    #[must_use]
    pub fn from_outcome(wdl: shakmaty_syzygy::Wdl, counter: u32) -> Rank {
        use shakmaty_syzygy::Wdl;
        Rank::own(match wdl {
            Wdl::Win if counter >= 100 => AmbiguousWdl::CursedWin,
            Wdl::Win if counter > 0 => AmbiguousWdl::MaybeWin,
            Wdl::Loss if counter >= 100 => AmbiguousWdl::BlessedLoss,
            Wdl::Loss if counter > 0 => AmbiguousWdl::MaybeLoss,
            settled => AmbiguousWdl::from(settled),
        })
        .reversed()
    }

    fn reversed(self) -> Rank {
        match self {
            Rank::Loss => Rank::Win,
            Rank::MaybeLoss => Rank::MaybeWin,
            Rank::BlessedLoss => Rank::CursedWin,
            Rank::Draw => Rank::Draw,
            Rank::CursedWin => Rank::BlessedLoss,
            Rank::MaybeWin => Rank::MaybeLoss,
            Rank::Win => Rank::Loss,
        }
    }

    /// The rank for the side to move itself, not turned round as the functions above turn it.
    pub(super) fn own(outcome: AmbiguousWdl) -> Rank {
        match outcome {
            AmbiguousWdl::Loss => Rank::Loss,
            AmbiguousWdl::MaybeLoss => Rank::MaybeLoss,
            AmbiguousWdl::BlessedLoss => Rank::BlessedLoss,
            AmbiguousWdl::Draw => Rank::Draw,
            AmbiguousWdl::CursedWin => Rank::CursedWin,
            AmbiguousWdl::MaybeWin => Rank::MaybeWin,
            AmbiguousWdl::Win => Rank::Win,
        }
    }
}

/// The best of the root's moves, by the tables.
pub struct Ranked {
    pub moves: Vec<Move>,
    pub best: Rank,
    /// The rank to report for the root. It is `best`, unless the tables are exact for the root
    /// itself and not for its moves.
    pub verdict: Rank,
    /// Whether the moves were ranked by distance and not by result alone. The search then stops
    /// asking the tables, because their answers would give the kept moves almost the same score.
    pub decided: bool,
}
