// SPDX-License-Identifier: GPL-3.0-or-later

//! How each training game gets its start. A stored game can be checked only while its seed still
//! gives the same start, so these tests compare with numbers worked out apart from the engine and
//! with games already stored.

use cadence_core::random::Rng;
use cadence_core::{Colour, Move, START_FEN, generate_legal};
use cadence_dataset::chunk::{
    GameRecord, KIND_STANDARD, KIND_UNIFORM, STANDARD_ARRAY, decode_move, encode_move,
};
use cadence_dataset::constants::{RANDOM_MOVES, SCREEN_NODES, WINDOW};
use cadence_engine::datagen::game::{self, Switches, ending};
use cadence_engine::datagen::game_seed;
use cadence_engine::datagen::packed::{self, chunk_seed};
use cadence_engine::datagen::starts::{self, Start};

use super::table;
use crate::support::board;

/// A stored game whose record counts no start turned down, so its first attempt is known to reach
/// the balance test.
const PASSED_AT_ONCE: u64 = 0xFE4A_3B21_5996_8006;

/// The start a game gets when the balance test passes everything.
fn untested(seed: u64, share: u8) -> Start {
    starts::choose(seed, share, None, |_| Some(0))
}

fn searched(seed: u64, share: u8) -> Start {
    let tt = table();
    starts::choose(seed, share, None, |at| starts::balance(at, &tt))
}

/// Everything about a start that its game's record holds.
fn stored(start: &Start) -> (u8, u16, u16, Vec<u16>, u16) {
    let moves = start.moves.iter().map(|&m| encode_move(m)).collect();
    (start.kind, start.white, start.black, moves, start.refused)
}

fn stored_in(record: &GameRecord) -> (u8, u16, u16, Vec<u16>, u16) {
    let moves = record.plies.clone();
    (
        record.kind,
        record.white,
        record.black,
        moves,
        record.refused,
    )
}

fn written(moves: &[Move]) -> String {
    let texts: Vec<String> = moves.iter().map(|m| m.to_uci_chess960()).collect();
    texts.join(" ")
}

// The draws

enum Next {
    /// The place of the first random move in the list of legal moves.
    Place(usize),
    /// White's back rank, then Black's.
    Ranks(u16, u16),
}

/// The run seed, the chunk, the game, the chunk's seed, the game's seed, the draw that decides the
/// kind, and what the first attempt draws next when half the games are standard.
const FIRST_DRAWS: [(u64, u32, u32, u64, u64, usize, Next); 9] = [
    (
        0x1,
        0,
        0,
        0x5E41_AB08_7439_611E,
        0xE281_95DD_D9EE_4956,
        20,
        Next::Place(18),
    ),
    (
        0x1,
        0,
        1,
        0x5E41_AB08_7439_611E,
        0x3FA2_5E16_57E0_24C1,
        89,
        Next::Ranks(837, 669),
    ),
    (
        0x1,
        0,
        2,
        0x5E41_AB08_7439_611E,
        0x90C2_4400_C951_0BF2,
        2,
        Next::Place(17),
    ),
    (
        0x1,
        0,
        999,
        0x5E41_AB08_7439_611E,
        0x5BD3_33B7_F06B_4211,
        67,
        Next::Ranks(775, 392),
    ),
    (
        0x1,
        7,
        0,
        0x7716_DA39_CBA2_75B2,
        0x0B77_1E28_40CE_D8DB,
        58,
        Next::Ranks(722, 726),
    ),
    (
        0x1,
        7,
        1,
        0x7716_DA39_CBA2_75B2,
        0xDFF4_7534_6529_3C66,
        29,
        Next::Place(17),
    ),
    (
        0x2A,
        0,
        0,
        0x57E1_FABA_6510_7204,
        0xC161_29EC_D0DC_5B93,
        79,
        Next::Ranks(885, 308),
    ),
    (
        0x2A,
        0,
        2,
        0x57E1_FABA_6510_7204,
        0x5AE4_F560_BD26_F9B6,
        9,
        Next::Place(7),
    ),
    (
        0x2A,
        7,
        999,
        0x1606_2D6C_1339_E500,
        0x2C3D_1F7B_2D20_53C6,
        1,
        Next::Place(10),
    ),
];

#[test]
fn a_game_s_first_draws_follow_from_its_seed() {
    let first_moves = generate_legal(&board(START_FEN));
    for (run, chunk, number, chunk_is, game_is, draw, next) in FIRST_DRAWS {
        let named = format!("run {run:x}, chunk {chunk}, game {number}");
        assert_eq!(chunk_seed(run, chunk), chunk_is, "{named}");
        let seed = game_seed(chunk_is, u64::from(number));
        assert_eq!(seed, game_is, "{named}");
        assert_eq!(Rng::new(seed).below(100), draw, "{named}");
        let start = untested(seed, 50);
        let ranks = (start.white, start.black);
        match next {
            Next::Place(place) => {
                assert_eq!(start.kind, KIND_STANDARD, "{named}");
                assert_eq!(ranks, (STANDARD_ARRAY, STANDARD_ARRAY), "{named}");
                assert_eq!(start.moves[0], first_moves.as_slice()[place], "{named}");
            }
            Next::Ranks(white, black) => {
                assert_eq!(start.kind, KIND_UNIFORM, "{named}");
                assert_eq!(ranks, (white, black), "{named}");
            }
        }
        assert_eq!(untested(seed, 0).kind, KIND_UNIFORM, "{named}");
        assert_eq!(untested(seed, 100).kind, KIND_STANDARD, "{named}");
    }
}

/// A random move is drawn as a place in this list, so another order would give every stored seed
/// another start.
#[test]
fn the_first_position_s_legal_moves_keep_their_order() {
    assert_eq!(
        written(generate_legal(&board(START_FEN)).as_slice()),
        "b1a3 b1c3 g1f3 g1h3 a2a3 a2a4 b2b3 b2b4 c2c3 c2c4 \
         d2d3 d2d4 e2e3 e2e4 f2f3 f2f4 g2g3 g2g4 h2h3 h2h4"
    );
}

/// The counts were worked out from the seeds alone, and each is close to its share of a thousand.
#[test]
fn the_share_decides_how_many_games_are_standard() {
    for (share, want) in [(0, 0), (10, 122), (50, 520), (90, 907), (100, 1_000)] {
        let mut standard = 0;
        for number in 0..1_000 {
            let start = untested(game_seed(chunk_seed(1, 0), number), share);
            if start.kind == KIND_STANDARD {
                standard += 1;
                assert_eq!(start.white, STANDARD_ARRAY, "game {number}");
                assert_eq!(start.black, STANDARD_ARRAY, "game {number}");
            }
            assert!(start.white < 960 && start.black < 960, "game {number}");
        }
        assert_eq!(standard, want, "a share of {share}");
    }
}

// Stored games

/// One stored chunk's games: the number, the seed, the kind, White's back rank and Black's, the
/// starts turned down, and the random moves.
const STORED: [(u32, u64, u8, u16, u16, u16, &str); 12] = [
    (
        0,
        0xBC1F_FADF_F52E_71A8,
        KIND_STANDARD,
        518,
        518,
        1,
        "f2f4 h7h6 b1a3 g7g5 f4g5 g8f6 g1f3 h6g5",
    ),
    (
        1,
        0xECBD_E5BC_4B15_8261,
        KIND_UNIFORM,
        917,
        107,
        0,
        "h1g3 a7a5 g3f5 h7h6 e2e3 a5a4 g2g4 d8c6",
    ),
    (
        2,
        0x7343_42D7_0C6B_19F6,
        KIND_UNIFORM,
        430,
        330,
        1,
        "e2e4 b7b6 a2a3 f7f5 d2d4 a7a5 b1d2 d7d6",
    ),
    (
        3,
        PASSED_AT_ONCE,
        KIND_STANDARD,
        518,
        518,
        0,
        "d2d3 b8a6 h2h4 g8h6 g1h3 e7e5 d3d4 d8h4",
    ),
    (
        10,
        0x9793_AF05_8626_A6E9,
        KIND_STANDARD,
        518,
        518,
        3,
        "e2e3 g8f6 b2b4 a7a5 a2a3 e7e6 c2c3 b8a6",
    ),
    (
        15,
        0xF185_3534_63F5_8581,
        KIND_STANDARD,
        518,
        518,
        2,
        "e2e3 g7g6 g1f3 d7d5 f1b5 b8d7 h1g1 d5d4",
    ),
    (
        31,
        0x1EF4_0995_B84E_590B,
        KIND_UNIFORM,
        315,
        929,
        2,
        "f2f3 h7h5 f1f2 d7d6 a1b3 c7c5 d2d3 c5c4",
    ),
    (
        36,
        0x47FB_9D04_40ED_8715,
        KIND_UNIFORM,
        83,
        244,
        3,
        "b1a3 g7g5 e2e4 f8g7 h2h3 e7e5 b2b4 e8e7",
    ),
    (
        62,
        0xAFDA_ACAB_EFC7_189D,
        KIND_STANDARD,
        518,
        518,
        4,
        "g2g3 a7a5 d2d4 c7c6 d1d3 d7d6 d3c4 a8a6",
    ),
    (
        85,
        0xC9AE_0B7B_0723_1F8D,
        KIND_UNIFORM,
        226,
        767,
        4,
        "f2f4 d8c6 b1c3 g7g6 c3a4 b7b5 h2h3 h7h5",
    ),
    (
        119,
        0x73A1_EBA5_7CFB_2E56,
        KIND_UNIFORM,
        827,
        735,
        5,
        "d2d4 e8f6 c1b3 f8e8 d1d2 f6e4 c2c3 g7g6",
    ),
    (
        160,
        0x26AF_E219_EC4C_DE23,
        KIND_STANDARD,
        518,
        518,
        5,
        "a2a4 g7g5 b2b4 b7b5 d2d3 d7d5 b1a3 c7c5",
    ),
];

/// The start a game gets after `refused` others. A start whose game is already over never reaches
/// the balance test, so how many the test itself must turn down is found by trying each number.
fn start_after(seed: u64, share: u8, refused: u16) -> Option<Start> {
    (0..=refused).find_map(|failing| {
        let mut left = failing;
        let start = starts::choose(seed, share, None, |_| {
            if left == 0 {
                return Some(0);
            }
            left -= 1;
            None
        });
        (start.refused == refused).then_some(start)
    })
}

/// Which starts the balance test passes depends on the evaluation of the build that played them, so
/// each record's own count of starts turned down stands in for the test.
#[test]
fn stored_games_get_their_starts_again_from_their_seeds() {
    let chunk = chunk_seed(0x0228_3D6B_F763_7ADB, 3_916);
    for (number, seed, kind, white, black, refused, moves) in STORED {
        assert_eq!(game_seed(chunk, u64::from(number)), seed, "game {number}");
        let found = start_after(seed, 50, refused);
        let start = found.unwrap_or_else(|| panic!("game {number}: no such start"));
        assert_eq!(start.kind, kind, "game {number}");
        assert_eq!((start.white, start.black), (white, black), "game {number}");
        assert_eq!(written(&start.moves), moves, "game {number}");
    }
}

// Starts turned down

/// `verify` refuses a chunk whose header names other values, so a change to one makes every stored
/// game impossible to check.
#[test]
fn the_settings_of_a_start_are_those_of_the_stored_games() {
    assert_eq!((RANDOM_MOVES, SCREEN_NODES, WINDOW), (8, 5_000, 200));
}

#[test]
fn a_start_passes_up_to_the_limit_for_either_side_and_never_without_a_score() {
    let answered = |first: Option<i32>| {
        let mut answers = [first, Some(0)].into_iter();
        let start = starts::choose(PASSED_AT_ONCE, 50, None, |_| {
            answers.next().expect("the second start passes")
        });
        (2 - answers.len(), start)
    };
    for score in [0, 200, -200] {
        let (tests, start) = answered(Some(score));
        assert_eq!((tests, start.refused), (1, 0), "{score}");
    }
    for first in [None, Some(201), Some(-201), Some(32_000), Some(-32_000)] {
        let (tests, start) = answered(first);
        assert_eq!((tests, start.refused), (2, 1), "{first:?}");
    }
}

/// The count may be a little above the balance test's own refusals, because a start whose game is
/// already over is turned down without being tested.
#[test]
fn a_start_turned_down_is_counted_and_replaced_by_one_of_the_same_kind() {
    const FAILING: u16 = 300;
    for number in 0..8 {
        let seed = game_seed(chunk_seed(1, 0), number);
        let mut tests = 0;
        let start = starts::choose(seed, 50, None, |_| {
            tests += 1;
            (tests > FAILING).then_some(0)
        });
        assert_eq!(tests, FAILING + 1, "game {number}");
        assert!(
            (FAILING..FAILING + 10).contains(&start.refused),
            "game {number}: {}",
            start.refused
        );
        assert_eq!(start.kind, untested(seed, 50).kind, "game {number}");
    }
}

/// The table is shared by the starts chosen here one after another, as a worker's is, and each must
/// still be the start that an empty table gives.
#[test]
fn a_chosen_start_is_even_and_does_not_depend_on_the_table() {
    let tt = table();
    for number in 0..4 {
        let seed = game_seed(chunk_seed(1, 0), number);
        let mut start = starts::choose(seed, 50, None, |at| starts::balance(at, &tt));
        let alone = searched(seed, 50);
        assert_eq!(stored(&start), stored(&alone), "game {number}");
        assert_eq!(start.moves.len(), RANDOM_MOVES, "game {number}");
        assert_eq!(start.position.side_to_move(), Colour::White);
        assert_eq!(ending(&start.position), None, "game {number}");
        let score = starts::balance(&mut start.position, &tt).expect("a score");
        assert!((-WINDOW..=WINDOW).contains(&score), "game {number}");
    }
}

// Whole games

fn ends_as_it_says(record: &GameRecord) {
    let mut line = record.start().expect("a start");
    for &(bits, _) in &record.moves {
        assert_eq!(ending(&line), None, "game {}: went on", record.index);
        let m = decode_move(&generate_legal(&line), bits).expect("a legal move");
        line.play(m);
    }
    let (how, result) = ending(&line).expect("the moves end the game");
    assert_eq!(
        (how.code(), result.code()),
        (record.ending, record.outcome),
        "game {}",
        record.index
    );
}

/// The first game is played with an empty table, and the second with what the first one left there.
#[test]
fn a_game_played_again_with_a_used_table_gives_the_same_record() {
    let (tt, chunk) = (table(), chunk_seed(1, 0));
    let play = || packed::play(chunk, 1, 50, Switches::default(), &tt, None);
    let record = play();
    assert_eq!(play(), record);
    assert_eq!((record.index, record.seed), (1, game_seed(chunk, 1)));
    ends_as_it_says(&record);
}

#[test]
fn data_generation_s_switches_leave_a_game_s_start_alone() {
    let chunk = chunk_seed(1, 0);
    let switches = Switches {
        stand_pat_fail_soft: true,
        table_margins: true,
    };
    let record = packed::play(chunk, 2, 50, switches, &table(), None);
    let plain = searched(game_seed(chunk, 2), 50);
    assert_eq!(stored_in(&record), stored(&plain));
    ends_as_it_says(&record);
}

/// Played with few nodes a move, so that several whole games stay quick.
#[test]
fn a_game_goes_on_from_its_start_to_the_ending_it_names() {
    const FEW_NODES: u64 = 200;
    let tt = table();
    for number in 0..4 {
        let seed = game_seed(chunk_seed(1, 0), number);
        let mut start = untested(seed, 50);
        let mut line = start.position.board().duplicate();
        let played = game::play(&mut start.position, FEW_NODES, &tt);
        for &(m, _) in &played.moves {
            assert_eq!(ending(&line), None, "game {number}: went on");
            assert!(generate_legal(&line).contains(m), "game {number}: {m:?}");
            line.play(m);
        }
        let end = Some((played.ending, played.outcome));
        assert_eq!(ending(&line), end, "game {number}");
        let again = game::play(&mut untested(seed, 50).position, FEW_NODES, &tt);
        assert_eq!(again, played, "game {number}");
    }
}
