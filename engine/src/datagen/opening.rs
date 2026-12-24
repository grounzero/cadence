// SPDX-License-Identifier: GPL-3.0-or-later

//! A double-Fischer start drawn uniformly, uniform random plies on top, and a shallow screen
//! refusing a start already decided. The three constants are chosen, not measured.

use cadence_core::chess960::{ARRAYS, dfrc_fen};
use cadence_core::position::Board;
use cadence_core::random::Rng;
use cadence_core::{Move, generate_legal};
use cadence_nnue::AnyNetwork;

use super::game;
use crate::position::Position;
use crate::score::{self, Score};
use crate::transposition_table::Table;

/// Half for each side.
pub const RANDOM_PLIES: usize = cadence_dataset::constants::RANDOM_PLIES;

/// Apart from a game move's count, so a change to that one draws the same starts.
pub const SCREEN_NODES: u64 = cadence_dataset::constants::SCREEN_NODES;

/// Drops gross imbalance without trying to keep a start balanced.
pub const WINDOW: i32 = cadence_dataset::constants::WINDOW;

pub struct Opening {
    pub white: u32,
    pub black: u32,
    pub plies: Vec<Move>,
    pub board: Position,
}

/// What screens a start, which a test replaces.
pub type Probe<'a> = dyn Fn(&mut Position, &Table) -> Option<Score> + 'a;

/// The standard array for both sides when `standard`, and otherwise two drawn uniformly; scored by
/// `net` where one is given, the screen included. `None` if the random plies end the game or the
/// screen refuses it, as it does a probe that did not finish.
fn draw_with(
    rng: &mut Rng,
    tt: &Table,
    probe: &Probe<'_>,
    standard: bool,
    net: Option<&AnyNetwork>,
) -> Option<Opening> {
    let (white, black) = if standard {
        let array = u32::from(cadence_dataset::chunk::STANDARD_ARRAY);
        (array, array)
    } else {
        (draw_array(rng), draw_array(rng))
    };
    let fen = dfrc_fen(white, black);
    let start = Board::from_fen(&fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
    let mut board = Position::scored_by(start, net.cloned());
    let mut plies = Vec::with_capacity(RANDOM_PLIES);
    for _ in 0..RANDOM_PLIES {
        let legal = generate_legal(&board);
        if legal.is_empty() {
            return None;
        }
        let m = legal.as_slice()[rng.below(legal.len())];
        board.play(m);
        plies.push(m);
    }
    if game::ending(&board).is_some() {
        return None;
    }
    let score = probe(&mut board, tt)?;
    (score::value(score).abs() <= WINDOW).then_some(Opening {
        white,
        black,
        plies,
        board,
    })
}

/// A start the screen refuses is drawn again under the same kind, so the share holds. Also returns
/// how many were refused.
pub fn next_of_kind(
    rng: &mut Rng,
    tt: &Table,
    standard: bool,
    probe: &Probe<'_>,
    net: Option<&AnyNetwork>,
) -> (Opening, u32) {
    let mut refused = 0;
    loop {
        if let Some(opening) = draw_with(rng, tt, probe, standard, net) {
            return (opening, refused);
        }
        refused += 1;
    }
}

fn draw_array(rng: &mut Rng) -> u32 {
    u32::try_from(rng.below(ARRAYS as usize)).expect("below the array count")
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use cadence_core::random::Rng;

    use super::{SCREEN_NODES, game, next_of_kind};
    use crate::datagen::HASH_MB;
    use crate::transposition_table::Table;

    /// A probe that does not finish refuses its start rather than reading as balanced.
    #[test]
    fn an_unfinished_probe_refuses_its_start() {
        let tt = Table::new(HASH_MB).expect("a datagen table");
        let calls = Cell::new(0);
        let probe = |board: &mut _, tt: &Table| {
            calls.set(calls.get() + 1);
            if calls.get() == 1 {
                None
            } else {
                game::probe(board, SCREEN_NODES, tt)
            }
        };
        let (_, refused) = next_of_kind(&mut Rng::new(3), &tt, false, &probe, None);
        assert_eq!(refused, 1, "the unfinished probe's start was taken");
    }
}
