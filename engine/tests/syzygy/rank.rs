// SPDX-License-Identifier: GPL-3.0-or-later

//! Ranks built by hand, with no table: rounded distances and outcomes without a distance.

use cadence_engine::score::{mate_in, mated_in, points};
use cadence_engine::syzygy::Rank;
use shakmaty_syzygy::{AmbiguousWdl, Dtz, MaybeRounded};

/// The side to move's outcome, read for the side that moved into it.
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

/// A rounded distance may be a ply longer than it reads, so one landing on the hundredth half-move
/// ranks between the two outcomes it may be, on either side and at any counter.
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

/// Wherever the counter has run, a distance ranks as the crate's own outcome for it reads.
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

/// A WDL table answers as though the move zeroed the counter, so a win or a loss it reads is settled
/// only with the counter at zero or at a hundred half-moves.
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

/// The tables cannot settle an unsettled rank, so the root reports what the search found.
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
