// SPDX-License-Identifier: GPL-3.0-or-later

//! A `Rank` orders the root's moves by the outcome a table gives them under the fifty-move rule.
//! The tables' answers are written by hand here, so no table file is needed.

use cadence_engine::score::{mate_in, mated_in, points};
use cadence_engine::syzygy::Rank;
use shakmaty_syzygy::{AmbiguousWdl, Dtz, MaybeRounded};

/// The crate gives the outcome for the side to move, and a rank is for the side that has just
/// moved, so each outcome is turned round.
fn for_mover(outcome: AmbiguousWdl) -> Rank {
    match outcome {
        AmbiguousWdl::Loss => Rank::Win,
        AmbiguousWdl::MaybeLoss => Rank::MaybeWin,
        AmbiguousWdl::BlessedLoss => Rank::CursedWin,
        AmbiguousWdl::Draw => Rank::Draw,
        AmbiguousWdl::CursedWin => Rank::BlessedLoss,
        AmbiguousWdl::MaybeWin => Rank::MaybeLoss,
        AmbiguousWdl::Win => Rank::Loss,
    }
}

/// A rounded distance may be one ply longer than it reads, so one that lands on the hundredth
/// half-move may be in time or too late. It ranks between those two outcomes.
#[test]
fn a_distance_at_the_hundredth_half_move_ranks_by_whether_it_was_rounded() {
    use MaybeRounded::{Precise, Rounded};
    let cases = [
        (Precise(Dtz(-99)), 1, Rank::Win),
        (Precise(Dtz(-100)), 1, Rank::CursedWin),
        (Rounded(Dtz(-98)), 1, Rank::Win),
        (Rounded(Dtz(-99)), 1, Rank::MaybeWin),
        (Rounded(Dtz(-100)), 1, Rank::CursedWin),
        (Rounded(Dtz(-100)), 0, Rank::MaybeWin),
        (Precise(Dtz(99)), 1, Rank::Loss),
        (Precise(Dtz(100)), 1, Rank::BlessedLoss),
        (Rounded(Dtz(98)), 1, Rank::Loss),
        (Rounded(Dtz(99)), 1, Rank::MaybeLoss),
        (Rounded(Dtz(100)), 1, Rank::BlessedLoss),
        (Rounded(Dtz(100)), 0, Rank::MaybeLoss),
        (Precise(Dtz(0)), 37, Rank::Draw),
    ];
    for (found, counter, rank) in cases {
        assert_eq!(
            Rank::from_distance(found, counter),
            rank,
            "{found:?} at {counter}"
        );
    }
}

/// The crate's own reading is the reference once the counter has started. At a counter of 0 it says
/// no rounded distance lands on the hundredth half-move, and `Rank` does not rely on that, so 0 is
/// left out.
#[test]
fn a_distance_ranks_as_the_crate_reads_it_once_the_counter_has_run() {
    for counter in 1..=120 {
        for plies in -130..=130 {
            for found in [
                MaybeRounded::Precise(Dtz(plies)),
                MaybeRounded::Rounded(Dtz(plies)),
            ] {
                assert_eq!(
                    Rank::from_distance(found, counter),
                    for_mover(AmbiguousWdl::from_dtz_and_halfmoves(found, counter)),
                    "{found:?} at {counter}"
                );
            }
        }
    }
}

/// A WDL file answers as if the counter had just been reset, so the win or loss it gives is certain
/// at 0. At 100 it is certainly drawn, and in between it may be either.
#[test]
fn an_outcome_without_a_distance_is_settled_only_at_the_counter_s_ends() {
    use shakmaty_syzygy::Wdl as W;
    let cases = [
        (W::Loss, 0, Rank::Win),
        (W::Loss, 1, Rank::MaybeWin),
        (W::Loss, 99, Rank::MaybeWin),
        (W::Loss, 100, Rank::CursedWin),
        (W::Win, 0, Rank::Loss),
        (W::Win, 50, Rank::MaybeLoss),
        (W::Win, 100, Rank::BlessedLoss),
        (W::BlessedLoss, 40, Rank::CursedWin),
        (W::CursedWin, 40, Rank::BlessedLoss),
        (W::Draw, 100, Rank::Draw),
    ];
    for (wdl, counter, rank) in cases {
        assert_eq!(
            Rank::from_outcome(wdl, counter),
            rank,
            "{wdl:?} at {counter}"
        );
    }
}

#[test]
fn an_unsettled_rank_reports_the_search_s_own_score() {
    for searched in [
        points(517),
        points(-517),
        points(0),
        mate_in(3),
        mated_in(2),
    ] {
        assert_eq!(Rank::MaybeWin.reported(searched), searched);
        assert_eq!(Rank::MaybeLoss.reported(searched), searched);
    }
}
