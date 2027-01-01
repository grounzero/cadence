// SPDX-License-Identifier: GPL-3.0-or-later

use crate::score::{ABORTED, INFINITE, Score};
use crate::search::Search;

/// All fields here must stay private, or a rule could forget the move left out or the tablebases.
#[derive(Clone, Copy)]
pub(super) struct NoMoveLeftOut(());

#[derive(Clone, Copy)]
pub(super) struct Exit(Score);

#[derive(Clone, Copy)]
pub(super) struct TableLimits {
    lowest: Score,
    highest: Score,
}

#[derive(Clone, Copy)]
pub(super) struct NodeValue(Score);

impl NoMoveLeftOut {
    pub(super) fn exit(self, score: Score) -> Exit {
        let Self(()) = self;
        Exit(score)
    }
}

impl Exit {
    pub(super) const STOPPED: Self = Self(ABORTED);

    pub(super) fn even_with_a_move_left_out(score: Score) -> Self {
        Self(score)
    }

    pub(super) fn before_the_tablebases(self) -> NodeValue {
        NodeValue(self.0)
    }

    pub(super) fn answered_by_the_tablebases(self) -> NodeValue {
        NodeValue(self.0)
    }

    pub(super) fn score(self) -> Score {
        self.0
    }
}

impl TableLimits {
    pub(super) fn none() -> Self {
        Self {
            lowest: -INFINITE,
            highest: INFINITE,
        }
    }

    pub(super) fn at_least(lowest: Score) -> Self {
        Self {
            lowest,
            ..Self::none()
        }
    }

    pub(super) fn at_most(highest: Score) -> Self {
        Self {
            highest,
            ..Self::none()
        }
    }

    pub(super) fn lowest(self) -> Score {
        self.lowest
    }

    pub(super) fn highest(self) -> Score {
        self.highest
    }

    pub(super) fn hold(self, exit: Exit) -> NodeValue {
        if exit.0 == ABORTED {
            return NodeValue::STOPPED;
        }
        NodeValue(exit.0.max(self.lowest).min(self.highest))
    }
}

impl NodeValue {
    pub(super) const STOPPED: Self = Self(ABORTED);

    pub(super) fn score(self) -> Score {
        self.0
    }
}

impl<S: crate::search::Settings> Search<'_, S> {
    pub(super) fn no_move_left_out(&self, ply: usize) -> Option<NoMoveLeftOut> {
        self.excluded[ply].is_null().then_some(NoMoveLeftOut(()))
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    #[kani::proof]
    fn only_the_stop_marker_passes_the_tablebases_limits() {
        let (score, limit): (Score, Score) = (kani::any(), kani::any());
        let scores = -INFINITE..=INFINITE;
        kani::assume(scores.contains(&score) && scores.contains(&limit));
        let exit = Exit::even_with_a_move_left_out(score);
        assert!(TableLimits::none().hold(exit).score() == score);
        assert!(TableLimits::at_least(limit).hold(exit).score() == score.max(limit));
        assert!(TableLimits::at_most(limit).hold(exit).score() == score.min(limit));
        let stopped = TableLimits::at_most(limit).hold(Exit::STOPPED);
        assert!(stopped.score() == ABORTED);
    }
}
