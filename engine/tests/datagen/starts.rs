// SPDX-License-Identifier: GPL-3.0-or-later

//! A stored game can be checked only while its seed still gives the same start, so these tests
//! compare with numbers worked out apart from the engine.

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

/// This stored game's record counts no start turned down, so its first attempt reaches the balance
/// test.
const PASSED_AT_ONCE: u64 = 0xFE4A_3B21_5996_8006;

fn untested(seed: u64, share: u8) -> Start {
    starts::choose(seed, share, None, |_| Some(0))
}

fn searched(seed: u64, share: u8) -> Start {
    let tt = table();
    starts::choose(seed, share, None, |at| starts::balance(at, &tt))
}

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

enum Next {
    Place(usize),
    Ranks { white: u16, black: u16 },
}

struct FirstDraws {
    run_seed: u64,
    chunk: u32,
    game: u32,
    chunk_seed: u64,
    game_seed: u64,
    kind_draw: usize,
    next_at_share_50: Next,
}

const FIRST_DRAWS: [FirstDraws; 9] = [
    FirstDraws {
        run_seed: 0x1,
        chunk: 0,
        game: 0,
        chunk_seed: 0x5E41_AB08_7439_611E,
        game_seed: 0xE281_95DD_D9EE_4956,
        kind_draw: 20,
        next_at_share_50: Next::Place(18),
    },
    FirstDraws {
        run_seed: 0x1,
        chunk: 0,
        game: 1,
        chunk_seed: 0x5E41_AB08_7439_611E,
        game_seed: 0x3FA2_5E16_57E0_24C1,
        kind_draw: 89,
        next_at_share_50: Next::Ranks {
            white: 837,
            black: 669,
        },
    },
    FirstDraws {
        run_seed: 0x1,
        chunk: 0,
        game: 2,
        chunk_seed: 0x5E41_AB08_7439_611E,
        game_seed: 0x90C2_4400_C951_0BF2,
        kind_draw: 2,
        next_at_share_50: Next::Place(17),
    },
    FirstDraws {
        run_seed: 0x1,
        chunk: 0,
        game: 999,
        chunk_seed: 0x5E41_AB08_7439_611E,
        game_seed: 0x5BD3_33B7_F06B_4211,
        kind_draw: 67,
        next_at_share_50: Next::Ranks {
            white: 775,
            black: 392,
        },
    },
    FirstDraws {
        run_seed: 0x1,
        chunk: 7,
        game: 0,
        chunk_seed: 0x7716_DA39_CBA2_75B2,
        game_seed: 0x0B77_1E28_40CE_D8DB,
        kind_draw: 58,
        next_at_share_50: Next::Ranks {
            white: 722,
            black: 726,
        },
    },
    FirstDraws {
        run_seed: 0x1,
        chunk: 7,
        game: 1,
        chunk_seed: 0x7716_DA39_CBA2_75B2,
        game_seed: 0xDFF4_7534_6529_3C66,
        kind_draw: 29,
        next_at_share_50: Next::Place(17),
    },
    FirstDraws {
        run_seed: 0x2A,
        chunk: 0,
        game: 0,
        chunk_seed: 0x57E1_FABA_6510_7204,
        game_seed: 0xC161_29EC_D0DC_5B93,
        kind_draw: 79,
        next_at_share_50: Next::Ranks {
            white: 885,
            black: 308,
        },
    },
    FirstDraws {
        run_seed: 0x2A,
        chunk: 0,
        game: 2,
        chunk_seed: 0x57E1_FABA_6510_7204,
        game_seed: 0x5AE4_F560_BD26_F9B6,
        kind_draw: 9,
        next_at_share_50: Next::Place(7),
    },
    FirstDraws {
        run_seed: 0x2A,
        chunk: 7,
        game: 999,
        chunk_seed: 0x1606_2D6C_1339_E500,
        game_seed: 0x2C3D_1F7B_2D20_53C6,
        kind_draw: 1,
        next_at_share_50: Next::Place(10),
    },
];

#[test]
fn a_game_s_first_draws_follow_from_its_seed() {
    let first_moves = generate_legal(&board(START_FEN));
    for first in FIRST_DRAWS {
        let named = format!(
            "run {:x}, chunk {}, game {}",
            first.run_seed, first.chunk, first.game
        );
        let chunk = chunk_seed(first.run_seed, first.chunk);
        assert_eq!(chunk, first.chunk_seed, "{named}");
        let seed = game_seed(first.chunk_seed, u64::from(first.game));
        assert_eq!(seed, first.game_seed, "{named}");
        assert_eq!(Rng::new(seed).below(100), first.kind_draw, "{named}");
        let start = untested(seed, 50);
        let ranks = (start.white, start.black);
        match first.next_at_share_50 {
            Next::Place(place) => {
                assert_eq!(start.kind, KIND_STANDARD, "{named}");
                assert_eq!(ranks, (STANDARD_ARRAY, STANDARD_ARRAY), "{named}");
                assert_eq!(start.moves[0], first_moves.as_slice()[place], "{named}");
            }
            Next::Ranks { white, black } => {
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

struct StoredGame {
    number: u32,
    seed: u64,
    kind: u8,
    white: u16,
    black: u16,
    refused: u16,
    moves: &'static str,
}

const STORED: [StoredGame; 12] = [
    StoredGame {
        number: 0,
        seed: 0xBC1F_FADF_F52E_71A8,
        kind: KIND_STANDARD,
        white: 518,
        black: 518,
        refused: 1,
        moves: "f2f4 h7h6 b1a3 g7g5 f4g5 g8f6 g1f3 h6g5",
    },
    StoredGame {
        number: 1,
        seed: 0xECBD_E5BC_4B15_8261,
        kind: KIND_UNIFORM,
        white: 917,
        black: 107,
        refused: 0,
        moves: "h1g3 a7a5 g3f5 h7h6 e2e3 a5a4 g2g4 d8c6",
    },
    StoredGame {
        number: 2,
        seed: 0x7343_42D7_0C6B_19F6,
        kind: KIND_UNIFORM,
        white: 430,
        black: 330,
        refused: 1,
        moves: "e2e4 b7b6 a2a3 f7f5 d2d4 a7a5 b1d2 d7d6",
    },
    StoredGame {
        number: 3,
        seed: PASSED_AT_ONCE,
        kind: KIND_STANDARD,
        white: 518,
        black: 518,
        refused: 0,
        moves: "d2d3 b8a6 h2h4 g8h6 g1h3 e7e5 d3d4 d8h4",
    },
    StoredGame {
        number: 10,
        seed: 0x9793_AF05_8626_A6E9,
        kind: KIND_STANDARD,
        white: 518,
        black: 518,
        refused: 3,
        moves: "e2e3 g8f6 b2b4 a7a5 a2a3 e7e6 c2c3 b8a6",
    },
    StoredGame {
        number: 15,
        seed: 0xF185_3534_63F5_8581,
        kind: KIND_STANDARD,
        white: 518,
        black: 518,
        refused: 2,
        moves: "e2e3 g7g6 g1f3 d7d5 f1b5 b8d7 h1g1 d5d4",
    },
    StoredGame {
        number: 31,
        seed: 0x1EF4_0995_B84E_590B,
        kind: KIND_UNIFORM,
        white: 315,
        black: 929,
        refused: 2,
        moves: "f2f3 h7h5 f1f2 d7d6 a1b3 c7c5 d2d3 c5c4",
    },
    StoredGame {
        number: 36,
        seed: 0x47FB_9D04_40ED_8715,
        kind: KIND_UNIFORM,
        white: 83,
        black: 244,
        refused: 3,
        moves: "b1a3 g7g5 e2e4 f8g7 h2h3 e7e5 b2b4 e8e7",
    },
    StoredGame {
        number: 62,
        seed: 0xAFDA_ACAB_EFC7_189D,
        kind: KIND_STANDARD,
        white: 518,
        black: 518,
        refused: 4,
        moves: "g2g3 a7a5 d2d4 c7c6 d1d3 d7d6 d3c4 a8a6",
    },
    StoredGame {
        number: 85,
        seed: 0xC9AE_0B7B_0723_1F8D,
        kind: KIND_UNIFORM,
        white: 226,
        black: 767,
        refused: 4,
        moves: "f2f4 d8c6 b1c3 g7g6 c3a4 b7b5 h2h3 h7h5",
    },
    StoredGame {
        number: 119,
        seed: 0x73A1_EBA5_7CFB_2E56,
        kind: KIND_UNIFORM,
        white: 827,
        black: 735,
        refused: 5,
        moves: "d2d4 e8f6 c1b3 f8e8 d1d2 f6e4 c2c3 g7g6",
    },
    StoredGame {
        number: 160,
        seed: 0x26AF_E219_EC4C_DE23,
        kind: KIND_STANDARD,
        white: 518,
        black: 518,
        refused: 5,
        moves: "a2a4 g7g5 b2b4 b7b5 d2d3 d7d5 b1a3 c7c5",
    },
];

/// A start whose game is already over never reaches the balance test, so how many the test itself
/// turned down is found by trying each number.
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
    for game in STORED {
        let number = game.number;
        let seed = game_seed(chunk, u64::from(number));
        assert_eq!(seed, game.seed, "game {number}");
        let found = start_after(seed, 50, game.refused);
        let start = found.unwrap_or_else(|| panic!("game {number}: no such start"));
        assert_eq!(start.kind, game.kind, "game {number}");
        let ranks = (start.white, start.black);
        assert_eq!(ranks, (game.white, game.black), "game {number}");
        assert_eq!(written(&start.moves), game.moves, "game {number}");
    }
}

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
