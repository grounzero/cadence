// SPDX-License-Identifier: GPL-3.0-or-later

//! Chooses the position each game is played from. Stored games are checked by drawing their starts
//! again from their seeds, so the order of the draws and the range of each may never change.

use std::io;
use std::sync::atomic::AtomicBool;

use cadence_core::chess960::{ARRAYS, dfrc_fen};
use cadence_core::position::Board;
use cadence_core::random::Rng;
use cadence_core::{Move, generate_legal};
use cadence_dataset::chunk::{KIND_STANDARD, KIND_UNIFORM, STANDARD_ARRAY};
use cadence_dataset::constants::{RANDOM_MOVES, SCREEN_NODES, WINDOW};
use cadence_nnue::AnyNetwork;

use super::game::ending;
use crate::position::Position;
use crate::score;
use crate::search::{Limits, Search};
use crate::transposition_table::Table;

#[derive(Debug)]
pub struct Start {
    pub kind: u8,
    pub white: u16,
    pub black: u16,
    pub moves: Vec<Move>,
    /// The game must go on from this very position, because the random moves are part of its
    /// history for the repetition and fifty-move rules.
    pub position: Position,
    /// Stops at the largest number a record can hold, so that a longer count cannot wrap round to a
    /// small one.
    pub refused: u16,
}

/// `balance` gives a position's score for the side to move, or `None` if it has none, which turns
/// the start down. It is passed in so that a test can choose starts without searching.
///
/// # Panics
///
/// If two back ranks give no legal position, which no numbers drawn here can do.
#[must_use]
pub fn choose(
    seed: u64,
    share: u8,
    net: Option<&AnyNetwork>,
    mut balance: impl FnMut(&mut Position) -> Option<i32>,
) -> Start {
    let mut rng = Rng::new(seed);
    // Drawn even when the share already decides the kind, so that every share leaves the same
    // numbers for the draws that follow.
    let kind = if rng.below(100) < usize::from(share) {
        KIND_STANDARD
    } else {
        KIND_UNIFORM
    };
    let mut refused = 0_u16;
    loop {
        let (white, black) = if kind == KIND_STANDARD {
            (STANDARD_ARRAY, STANDARD_ARRAY)
        } else {
            // White's is drawn first, and stored games depend on that order.
            (back_rank_number(&mut rng), back_rank_number(&mut rng))
        };
        let fen = dfrc_fen(u32::from(white), u32::from(black));
        let board = Board::from_fen(&fen).expect("two back ranks give a legal position");
        let mut position = Position::scored_by(board, net.cloned());
        if let Some(moves) = open(&mut position, &mut rng, &mut balance) {
            return Start {
                kind,
                white,
                black,
                moves,
                position,
                refused,
            };
        }
        refused = refused.saturating_add(1);
    }
}

fn back_rank_number(rng: &mut Rng) -> u16 {
    rng.below(ARRAYS as usize) as u16
}

/// Gives the random moves it played, or `None` if the start is turned down. A position with no
/// legal move must end the attempt without another draw, or every later draw of the game would
/// change.
fn open(
    position: &mut Position,
    rng: &mut Rng,
    mut balance: impl FnMut(&mut Position) -> Option<i32>,
) -> Option<Vec<Move>> {
    let mut moves = Vec::with_capacity(RANDOM_MOVES);
    for _ in 0..RANDOM_MOVES {
        let legal = generate_legal(position);
        if legal.is_empty() {
            return None;
        }
        let m = legal.as_slice()[rng.below(legal.len())];
        position.play(m);
        moves.push(m);
    }
    if ending(position).is_some() {
        return None;
    }
    let score = balance(position)?;
    (-WINDOW..=WINDOW).contains(&score).then_some(moves)
}

/// The score that decides whether a start is even enough to play from. It uses the search that
/// plays the engine's own games, so that no switch of data generation can change a game's start.
#[must_use]
pub fn balance(position: &mut Position, tt: &Table) -> Option<i32> {
    score_within(position, SCREEN_NODES, tt)
}

/// `None` if not even depth 1 was finished, because the 0 such a search reports would pass for an
/// even position.
fn score_within(position: &mut Position, nodes: u64, tt: &Table) -> Option<i32> {
    tt.clear();
    let stop = AtomicBool::new(false);
    let mut search = Search::new(&stop, tt);
    search.set_limits(Limits {
        nodes: Some(nodes),
        ..Limits::default()
    });
    search.run(position, &mut io::sink());
    search.verdict().map(|verdict| score::value(verdict.score))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datagen::HASH_MB;

    const OPEN_GAME: &str = "r1bqkbnr/pppp1ppp/2n5/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R w KQkq - 2 3";

    fn at(fen: &str) -> Position {
        Position::new(Board::from_fen(fen).expect("a fen"))
    }

    fn table() -> Table {
        Table::new(HASH_MB).expect("a datagen table")
    }

    /// Opens from `fen`, which must be turned down without a balance test after exactly `draws`
    /// draws.
    fn turned_down_after(fen: &str, draws: usize) {
        let (mut used, mut counted) = (Rng::new(7), Rng::new(7));
        let mut tested = false;
        let opened = open(&mut at(fen), &mut used, |_| {
            tested = true;
            Some(0)
        });
        assert_eq!(opened, None, "{fen}");
        assert!(!tested, "{fen}: the balance test was run");
        for _ in 0..draws {
            counted.next_u64();
        }
        assert_eq!(used.next_u64(), counted.next_u64(), "{fen}: the draws");
    }

    #[test]
    fn a_position_with_no_legal_move_is_turned_down_without_another_draw() {
        turned_down_after("7k/6Q1/6K1/8/8/8/8/8 b - - 0 1", 0);
        // White's only move takes the queen, and Black is then in stalemate.
        turned_down_after("7k/5Q2/8/8/8/8/1q6/K7 w - - 0 1", 1);
    }

    /// Two bare kings always have a move, so all the random moves are played before the game is
    /// found to be over.
    #[test]
    fn a_game_over_after_the_random_moves_is_turned_down_untested() {
        turned_down_after("8/8/8/4k3/8/8/8/4K3 w - - 0 1", RANDOM_MOVES);
    }

    #[test]
    fn a_search_that_finished_no_depth_has_no_score() {
        let tt = table();
        assert_eq!(score_within(&mut at(OPEN_GAME), 1, &tt), None);
        assert!(balance(&mut at(OPEN_GAME), &tt).is_some());
    }

    #[test]
    fn the_balance_test_ignores_what_the_table_held_and_leaves_the_position_alone() {
        let mut position = at(OPEN_GAME);
        let key = position.key();
        let fresh = balance(&mut position, &table());
        assert_eq!(position.key(), key, "the position was changed");
        let used = table();
        // A longer search of the same position leaves deeper entries for it, which could change
        // the score if they were still there.
        let _ = score_within(&mut position, 4 * SCREEN_NODES, &used);
        assert_eq!(balance(&mut position, &used), fresh);
    }
}
