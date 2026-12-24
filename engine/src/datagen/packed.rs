// SPDX-License-Identifier: GPL-3.0-or-later

//! The packed writer: chunks of games under a run seed, closed whole, paused or stopped by files in
//! its directory. A kill leaves a `.tmp` of whole records that `repair` closes.

mod chunk;
mod repair;
mod run;
mod settings;

use cadence_core::Move;
use cadence_core::random::Rng;
use cadence_dataset::chunk::{
    GameRecord, KIND_STANDARD, KIND_UNIFORM, NO_SCORE, SCORE_LIMIT, encode_move,
};
use cadence_nnue::AnyNetwork;

use super::game::{self, Label, Switches};
use super::opening::{self, Probe};
use super::{NODES, game_seed};
use crate::score;
use crate::transposition_table::Table;
pub use repair::{repair, repair_with};
pub use run::{Player, Written, run, utc};
pub use settings::{Build, Settings, build_refusal, parse_seed, settings_from_args};

/// The chunk index's seed is the run seed's game seed at that index.
#[must_use]
pub fn chunk_seed(run_seed: u64, chunk_index: u32) -> u64 {
    game_seed(run_seed, u64::from(chunk_index))
}

/// The first draw of a game's stream, made whatever the share so the rest of the stream does not
/// depend on it.
pub fn start_kind(rng: &mut Rng, share: u8) -> u8 {
    if rng.below(100) < usize::from(share) {
        KIND_STANDARD
    } else {
        KIND_UNIFORM
    }
}

/// A function of the chunk seed, the index, the share and the net alone, whatever `tt` held before;
/// the handcrafted evaluation plays where `net` is `None`.
#[must_use]
pub fn play(
    chunk_seed: u64,
    index: u32,
    share: u8,
    switches: Switches,
    tt: &Table,
    net: Option<&AnyNetwork>,
) -> GameRecord {
    let probe = |board: &mut _, tt: &Table| game::probe(board, opening::SCREEN_NODES, tt);
    play_with(chunk_seed, index, share, switches, tt, &probe, net)
}

/// `probe` screens a start, so a test can refuse some. The switches reach the game's searches and
/// not the screen's, so every setting draws the same starts.
///
/// # Panics
///
/// If a score is one [`stored_score`] refuses, which no finished search of a game gives.
pub fn play_with(
    chunk_seed: u64,
    index: u32,
    share: u8,
    switches: Switches,
    tt: &Table,
    probe: &Probe<'_>,
    net: Option<&AnyNetwork>,
) -> GameRecord {
    let seed = game_seed(chunk_seed, u64::from(index));
    let mut rng = Rng::new(seed);
    let kind = start_kind(&mut rng, share);
    let (mut start, refused) =
        opening::next_of_kind(&mut rng, tt, kind == KIND_STANDARD, probe, net);
    let played = game::play_as(&mut start.board, NODES, tt, switches);
    GameRecord {
        index,
        seed,
        kind,
        white: u16::try_from(start.white).expect("an array number"),
        black: u16::try_from(start.black).expect("an array number"),
        plies: start.plies.iter().map(|&m| encode_move(m)).collect(),
        moves: played
            .moves
            .iter()
            .map(|&(m, label)| (encode_move(m), stored_score(m, label)))
            .collect(),
        outcome: played.outcome.code(),
        ending: played.ending.code(),
        refused: u16::try_from(refused).unwrap_or(u16::MAX),
    }
}

/// The label's score as a record holds it beside `played`, and `NO_SCORE` where the search finished
/// no depth. The score is the label's move's, which the filter reads beside the played move's
/// noisiness, so the two moves must agree in it.
///
/// # Panics
///
/// If the label's move and `played` differ in noisiness, if the score lies outside the record's
/// range, or if it is decided and not a mate. No search of a game loads a table.
fn stored_score(played: Move, label: Option<Label>) -> i16 {
    label.map_or(NO_SCORE, |label| {
        let (named, s) = (label.mv(), label.score());
        assert!(
            named == played || named.is_noisy() == played.is_noisy(),
            "a label for {named:?} beside {played:?}, which differs from it in noisiness"
        );
        let number = score::value(s);
        assert!(
            score::is_mate(s) || !score::is_decisive(s),
            "a decided score of {number} that is not a mate"
        );
        i16::try_from(number)
            .ok()
            .filter(|n| n.abs() <= SCORE_LIMIT)
            .unwrap_or_else(|| panic!("a score of {number} outside the record's range"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadence_core::Square;

    use crate::score::{Score, points};
    use crate::search::Verdict;

    const QUIET: Move = Move::new_quiet(Square::E2, Square::E4);
    const OTHER_QUIET: Move = Move::new_quiet(Square::G1, Square::F3);
    const CAPTURE: Move = Move::new_capture(Square::D4, Square::E5);

    fn named(mv: Move, score: Score) -> Label {
        Label::from(Verdict {
            mv,
            score,
            depth: 1,
        })
    }

    fn stored(score: Score) -> i16 {
        stored_score(QUIET, Some(named(QUIET, score)))
    }

    #[test]
    fn a_record_holds_an_evaluation_a_mate_and_an_unfinished_search() {
        assert_eq!(stored_score(QUIET, None), NO_SCORE);
        assert_eq!(stored(points(-37)), -37);
        assert_eq!(stored(score::below(score::MAX_EVAL)), 29_999);
        assert_eq!(stored(score::mate_in(3)), 31_997);
        assert_eq!(stored(score::mated_in(0)), -32_000);
    }

    /// The later-move rule plays a move like the completed iteration's in noisiness, and the record
    /// holds that iteration's score beside it.
    #[test]
    fn a_label_for_another_move_of_the_same_kind_is_held_beside_the_move_played() {
        assert_eq!(
            stored_score(OTHER_QUIET, Some(named(QUIET, points(12)))),
            12
        );
    }

    #[test]
    #[should_panic(expected = "which differs from it in noisiness")]
    fn a_label_for_a_quiet_move_beside_a_capture_is_refused() {
        let _ = stored_score(CAPTURE, Some(named(QUIET, points(12))));
    }

    #[test]
    #[should_panic(expected = "a decided score of 31743 that is not a mate")]
    fn a_table_s_win_is_refused() {
        let _ = stored(score::tb_win_in(0));
    }

    #[test]
    #[should_panic(expected = "that is not a mate")]
    fn a_table_s_loss_at_the_band_s_edge_is_refused() {
        let _ = stored(-score::TB_WIN_IN_MAX_PLY);
    }

    #[test]
    #[should_panic(expected = "outside the record's range")]
    fn a_score_past_the_mate_is_refused() {
        let _ = stored(score::INFINITE);
    }
}
