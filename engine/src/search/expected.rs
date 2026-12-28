// SPDX-License-Identifier: GPL-3.0-or-later

//! What a node is expected to return, judged from how its parent searched it. Late move reductions
//! use it to reduce more where a cut is expected.

/// `Pv` has an open window, `Cut` is expected to score at least beta, and `All` at most alpha.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Expected {
    Pv,
    Cut,
    All,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Via {
    /// The first move, with the parent's own window.
    First,
    /// Again with an open window, because the move beat alpha in a null window.
    Open,
    /// A late move at reduced depth, in a null window.
    Reduced,
    /// Any other null window at full depth, `ProbCut`'s included.
    Null,
}

impl Expected {
    /// In a null window at full depth, the children of a cut node are expected not to cut, and
    /// those of any other node are.
    #[must_use]
    pub const fn child(self, via: Via) -> Expected {
        match (via, self) {
            (Via::Open, _) | (Via::First, Expected::Pv) => Expected::Pv,
            (Via::First | Via::Null, Expected::Cut) => Expected::All,
            (Via::Reduced | Via::First | Via::Null, _) => Expected::Cut,
        }
    }
}

#[cfg(debug_assertions)]
use cadence_core::Move;

/// One call into the main search, recorded by debug builds for the tests.
#[cfg(debug_assertions)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Call {
    pub ply: usize,
    pub depth: u32,
    /// `None` where the caller chose the kind itself, as the root, the null move, a verification
    /// and the tests do.
    pub asked: Option<(Expected, Via)>,
    pub kind: Expected,
    pub open: bool,
    /// `Move::NULL` at the first ply recorded and after a null move.
    pub moved: Move,
    /// How many plies of extension the line took to reach this call.
    pub extensions: u32,
    /// How many verifications this call is inside. The first call of each has the same ply as the
    /// node it searches again.
    pub verifying: u32,
}
