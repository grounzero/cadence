// SPDX-License-Identifier: GPL-3.0-or-later

//! The board, and whatever must move in step with it: the accumulator stack when a net scores the
//! search, and nothing else.

use core::ops::Deref;
use std::sync::Arc;

use cadence_core::position::Board;
use cadence_core::{DirtyPieces, Move};
use cadence_nnue::net::EMBEDDED;
use cadence_nnue::{AccumulatorStack, AnyNetwork, HIDDEN, Network, WIDE, WIDER, output_bucket};

use crate::score::{self, Score};

/// The net and the accumulators its search walks, one a ply, at the width the net's header names.
enum Inference {
    Narrow(Arc<Network<HIDDEN>>, AccumulatorStack<HIDDEN>),
    Wide(Arc<Network<WIDE>>, AccumulatorStack<WIDE>),
    Wider(Arc<Network<WIDER>>, AccumulatorStack<WIDER>),
}

/// The same body for each width, so the narrow net's code is exactly what it was before the wide
/// one existed.
macro_rules! each {
    ($inference:expr, |$net:ident, $stack:ident| $body:expr) => {
        match $inference {
            Inference::Narrow($net, $stack) => $body,
            Inference::Wide($net, $stack) => $body,
            Inference::Wider($net, $stack) => $body,
        }
    };
}

/// No `DerefMut`: the methods below are the only way to move the position, which keeps the
/// accumulator's cursor in step with the board's.
pub struct Position {
    board: Board,
    inference: Option<Inference>,
}

/// The net in `bytes`, as a build ships one: `None` for no bytes, and the loader's refusal as text.
///
/// # Errors
///
/// A net the loader refuses, a canary's or an outside dataset's other than `LEELA_MIX`.
pub fn shipped_net_in(bytes: &[u8]) -> Result<Option<AnyNetwork>, String> {
    AnyNetwork::shipped(bytes)
        .transpose()
        .map_err(|e| e.to_string())
}

/// The net this build ships.
///
/// # Errors
///
/// As `shipped_net_in`.
pub fn shipped_net() -> Result<Option<AnyNetwork>, String> {
    shipped_net_in(EMBEDDED)
}

impl Position {
    /// Scored by the handcrafted evaluation.
    #[must_use]
    pub fn new(board: Board) -> Position {
        Position {
            board,
            inference: None,
        }
    }

    /// Scored by `net` from here on, its accumulator refreshed from the board.
    #[must_use]
    pub fn with_net(board: Board, net: impl Into<AnyNetwork>) -> Position {
        let inference = match net.into() {
            AnyNetwork::Narrow(net) => {
                let stack = AccumulatorStack::new(&net, &board);
                Inference::Narrow(net, stack)
            }
            AnyNetwork::Wide(net) => {
                let stack = AccumulatorStack::new(&net, &board);
                Inference::Wide(net, stack)
            }
            AnyNetwork::Wider(net) => {
                let stack = AccumulatorStack::new(&net, &board);
                Inference::Wider(net, stack)
            }
        };
        Position {
            board,
            inference: Some(inference),
        }
    }

    /// Scored by `net` where there is one, by the handcrafted evaluation otherwise.
    #[must_use]
    pub fn scored_by(board: Board, net: Option<AnyNetwork>) -> Position {
        match net {
            Some(net) => Position::with_net(board, net),
            None => Position::new(board),
        }
    }

    /// The same board and net with accumulators of its own, for a helper thread's search.
    #[must_use]
    pub fn fork(&self) -> Position {
        let board = self.board.duplicate();
        match &self.inference {
            Some(Inference::Narrow(net, _)) => Position::with_net(board, Arc::clone(net)),
            Some(Inference::Wide(net, _)) => Position::with_net(board, Arc::clone(net)),
            Some(Inference::Wider(net, _)) => Position::with_net(board, Arc::clone(net)),
            None => Position::new(board),
        }
    }

    #[must_use]
    pub fn board(&self) -> &Board {
        &self.board
    }

    #[must_use]
    pub fn into_board(self) -> Board {
        self.board
    }

    /// `None` where the handcrafted evaluation scores the position; held strictly inside the
    /// evaluation's range, as that evaluation is, below every mate and tablebase score.
    #[must_use]
    pub fn net_eval(&self) -> Option<Score> {
        let stm = self.board.side_to_move();
        let bucket = output_bucket(self.board.occupied().count());
        self.inference.as_ref().map(|i| {
            let value = each!(i, |net, stack| net.evaluate(stack.current(), stm, bucket));
            score::evaluation(value)
        })
    }

    /// Which parameter set the search reads follows this.
    #[must_use]
    pub fn scored_by_net(&self) -> bool {
        self.inference.is_some()
    }

    /// Plies the accumulators stand above their root, which every search must leave at zero.
    #[must_use]
    pub fn net_ply(&self) -> Option<usize> {
        self.inference
            .as_ref()
            .map(|i| each!(i, |_net, stack| stack.depth()))
    }

    #[inline]
    pub fn make_move(&mut self, m: Move) -> DirtyPieces {
        self.make_move_then(m, |_| {})
    }

    /// As [`Position::make_move`], handing `moved` the child's key once the board has moved and
    /// before the accumulator does, so the caller can fetch the child's table entry meanwhile.
    #[inline]
    pub fn make_move_then(&mut self, m: Move, moved: impl FnOnce(u64)) -> DirtyPieces {
        let dirty = self.board.make_move(m);
        moved(self.board.key());
        if let Some(i) = &mut self.inference {
            each!(i, |net, stack| stack.push(net, &dirty, &self.board));
        }
        dirty
    }

    #[inline]
    pub fn unmake_move(&mut self, m: Move) {
        self.board.unmake_move(m);
        if let Some(i) = &mut self.inference {
            each!(i, |_net, stack| stack.pop());
        }
    }

    #[inline]
    pub fn make_null_move(&mut self) {
        self.board.make_null_move();
        if let Some(i) = &mut self.inference {
            each!(i, |_net, stack| stack.push_unchanged());
        }
    }

    /// Keeps `m` in the key history rather than on the search stack: the `position ... moves ...`
    /// path, not one the search takes, so the accumulator starts again from the new root.
    #[inline]
    pub fn play(&mut self, m: Move) {
        self.board.play(m);
        if let Some(i) = &mut self.inference {
            let board = &self.board;
            each!(i, |net, stack| stack.reset(net, board));
        }
    }

    #[inline]
    pub fn unmake_null_move(&mut self) {
        self.board.unmake_null_move();
        if let Some(i) = &mut self.inference {
            each!(i, |_net, stack| stack.pop());
        }
    }
}

impl core::fmt::Debug for Position {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.board.fmt(f)
    }
}

impl Deref for Position {
    type Target = Board;

    #[inline]
    fn deref(&self) -> &Board {
        &self.board
    }
}

#[cfg(test)]
mod tests {
    use cadence_core::position::Board;
    use cadence_core::{START_FEN, generate_legal, parse_uci};
    use cadence_nnue::{Network, Provenance};

    use super::Position;

    fn start() -> Position {
        let net: Network = Network::seeded(7, Provenance::SelfPlay);
        Position::with_net(Board::from_fen(START_FEN).expect("the start"), net)
    }

    /// The hook is handed the child's key once, and the position is the one `make_move` leaves.
    #[test]
    fn make_move_then_hands_over_the_child_s_key_and_moves_as_make_move_does() {
        let (mut plain, mut hooked) = (start(), start());
        let m = parse_uci(&generate_legal(&plain), "g1f3").expect("a legal move");
        let _ = plain.make_move(m);
        let mut seen = Vec::new();
        let _ = hooked.make_move_then(m, |key| seen.push(key));
        assert_eq!(seen, vec![plain.key()], "the child's key, once");
        assert_eq!(hooked.key(), plain.key());
        assert!(plain.net_eval().is_some(), "a position with a net");
        assert_eq!(
            hooked.net_eval(),
            plain.net_eval(),
            "the accumulator moved alike"
        );
    }
}
