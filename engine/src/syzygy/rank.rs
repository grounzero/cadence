// SPDX-License-Identifier: GPL-3.0-or-later

//! How a table's result orders the root's moves.

use cadence_core::Move;
use shakmaty_syzygy::{AmbiguousWdl, Dtz, MaybeRounded};

use crate::score::{DRAW, Score, is_mate, tb_loss_in, tb_win_in};

/// A root move's outcome for the side that plays it, under the fifty-move counter it is played at,
/// ordered as the crate orders its outcomes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    Loss,
    /// A loss the counter may save, which the table cannot settle.
    MaybeLoss,
    /// A loss the counter saves.
    BlessedLoss,
    Draw,
    /// A win the counter does not allow.
    CursedWin,
    /// A win the counter may not allow, which the table cannot settle.
    MaybeWin,
    Win,
}

impl Rank {
    /// What a root of this rank reports: the search's own mate for the side the table says wins,
    /// and otherwise the table's verdict, a draw wherever the fifty-move counter makes one.
    #[must_use]
    pub fn reported(self, searched: Score) -> Score {
        match self {
            Rank::Win if is_mate(searched) && searched > DRAW => searched,
            Rank::Win => tb_win_in(1),
            Rank::Loss if is_mate(searched) && searched < DRAW => searched,
            Rank::Loss => tb_loss_in(1),
            // The counter decides these and the table cannot say how, so the search speaks.
            Rank::MaybeWin | Rank::MaybeLoss => searched,
            Rank::CursedWin | Rank::Draw | Rank::BlessedLoss => DRAW,
        }
    }

    /// The rank of a move into a position whose side to move is `found` plies from zeroing, the
    /// move leaving the counter at `counter`.
    #[must_use]
    pub fn from_distance(found: MaybeRounded<Dtz>, counter: u32) -> Rank {
        let (Dtz(plies), rounded) = match found {
            MaybeRounded::Rounded(d) => (d, true),
            MaybeRounded::Precise(d) => (d, false),
        };
        let to_move_wins = plies > 0;
        let total = plies.unsigned_abs().saturating_add(counter);
        // A rounded distance may be a ply longer than it reads, so one landing on the hundredth
        // half-move is either outcome; the crate says none lands there after zeroing, and this does
        // not rely on it.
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

    /// The same from what a WDL table holds, the outcome for the side to move as though the move
    /// had zeroed the counter, which a counter run part-way leaves unsettled.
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

    /// The same outcome for the other side.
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

    /// The side to move's own rank.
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

/// The root moves a table ranks best.
pub struct Ranked {
    pub moves: Vec<Move>,
    pub best: Rank,
    /// What the root reports: `best`, or the root's own outcome where that is exact and the moves'
    /// ranks are not.
    pub verdict: Rank,
    /// Ranked by distance to zeroing, so the result is settled and a probe in the search would only
    /// flatten the kept moves' scores into one band.
    pub decided: bool,
}
