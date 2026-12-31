// SPDX-License-Identifier: GPL-3.0-or-later

use crate::score::{ABORTED, Score};
use crate::search::Search;

/// Both types' fields must stay private, so that no rule can forget the move left out.
#[derive(Clone, Copy)]
pub(super) struct NoMoveLeftOut(());

#[derive(Clone, Copy)]
pub(super) struct Exit(Score);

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

    pub(super) fn score(self) -> Score {
        self.0
    }
}

impl<S: crate::search::Settings> Search<'_, S> {
    pub(super) fn no_move_left_out(&self, ply: usize) -> Option<NoMoveLeftOut> {
        self.excluded[ply].is_null().then_some(NoMoveLeftOut(()))
    }
}
