// SPDX-License-Identifier: GPL-3.0-or-later

//! Most tests here use only kings, because a king can come back to its square in three moves
//! instead of two, and with a null move (a pass) in between that brings back the same position
//! without a real repetition. Moves before the root are made with `play`, as the `position` command
//! makes them, and moves in the search with `make_move` and `make_null_move`.

mod support;

use cadence_core::position::Board;
use cadence_core::{Move, Square, generate_legal};

const P0: &str = "4k3/8/8/8/8/8/8/4K3 w - - 0 1";

fn mv(board: &Board, uci: &str) -> Move {
    let legal = generate_legal(board);
    cadence_core::parse_uci(&legal, uci)
        .unwrap_or_else(|| panic!("{uci} is not legal in {board:?}"))
}

/// Plays `moves` from `P0` as moves of the game, before any search.
fn after(moves: &str) -> Board {
    let mut board = Board::from_fen(P0).expect("P0 parses");
    for m in moves.split_whitespace() {
        let m = mv(&board, m);
        board.play(m);
    }
    board
}

/// Makes `moves` as the search would, where `-` is a null move.
fn line(board: &mut Board, moves: &str) -> Vec<Option<Move>> {
    let mut made = Vec::new();
    for tok in moves.split_whitespace() {
        if tok == "-" {
            board.make_null_move();
            made.push(None);
        } else {
            let m = mv(board, tok);
            board.make_move(m);
            made.push(Some(m));
        }
    }
    made
}

fn unwind(board: &mut Board, made: &[Option<Move>]) {
    for m in made.iter().rev() {
        match m {
            Some(m) => board.unmake_move(*m),
            None => board.unmake_null_move(),
        }
    }
}

#[test]
fn a_position_repeats_once_in_the_search_or_three_times_in_all() {
    let moves = ["e1e2", "e8e7", "e2e1", "e7e8"].repeat(2);
    for (name, game, search, want) in [
        ("a new position", 0, 0, false),
        ("one move short of the root", 0, 3, false),
        ("the root again", 0, 4, true),
        ("a later position of the search again", 0, 6, true),
        ("twice in the game", 4, 0, false),
        ("twice in the game, Black to move", 5, 0, false),
        ("once in the game and once in the search", 1, 3, false),
        ("the same with Black to move", 5, 2, false),
        ("once in the game and twice in the search", 1, 7, true),
        ("twice in the game and once in the search", 5, 3, true),
        ("three times in the game", 8, 0, true),
    ] {
        let mut board = after(&moves[..game].join(" "));
        let before = board.is_repetition();
        let made = line(&mut board, &moves[game..game + search].join(" "));
        assert_eq!(board.is_repetition(), want, "{name}");
        unwind(&mut board, &made);
        assert_eq!(board.is_repetition(), before, "{name}, taken back");
    }
}

#[test]
fn a_different_side_to_move_is_a_different_position() {
    // White's king comes back in three moves and Black's in two, so only the side to move differs
    // from the root.
    let root = Board::from_fen(P0).expect("P0 parses");
    let mut board = root.duplicate();
    line(&mut board, "e1d1 e8d8 d1d2 d8e8 d2e1");
    assert_ne!(board.side_to_move(), root.side_to_move());
    for square in Square::all() {
        assert_eq!(board.piece_at(square), root.piece_at(square), "{square}");
    }
    assert!(!board.is_repetition());
}

/// A null move lets one side move twice running, so Kd8, Ke1, Kd7, null, Ke8 brings back P0 with
/// White to move. The keys are the same, but it is no repetition, because nobody can pass in a real
/// game. Only this test and the next read the count of moves since a null move as moves are made.
#[test]
fn occurrences_separated_by_a_null_move_are_not_a_repetition() {
    let mut board = after("e1e2 e8e7 e2e1 e7e8 e1e2");
    line(&mut board, "e8d8 e2e1 d8d7 - d7e8");
    assert_eq!(board.plies_from_null(), 1);
    let p0 = Board::from_fen(P0).expect("P0 parses");
    assert_eq!(board.key(), p0.key(), "the keys agree -- that is the point");
    assert!(
        !board.is_repetition(),
        "a null move stands between this position and both earlier ones"
    );
}

/// The root is six plies back with the same key, so only stopping at the null move keeps the scan
/// from counting it. No other test notices a scan that never looks six plies back.
#[test]
fn a_return_to_the_root_across_a_null_move_is_not_a_repetition() {
    let mut board = Board::from_fen(P0).expect("P0 parses");
    line(&mut board, "e1d1 - d1d2 e8d8 d2e1 d8e8");
    let p0 = Board::from_fen(P0).expect("P0 parses");
    assert_eq!(board.key(), p0.key());
    assert_eq!(board.plies_from_null(), 4);
    assert!(!board.is_repetition());

    // The same return made with real moves on both sides is a repetition.
    let mut board = Board::from_fen(P0).expect("P0 parses");
    line(&mut board, "e1d1 e8d8 d1d2 d8d7 d2e1 d7e8");
    assert_eq!(board.key(), p0.key());
    assert!(board.is_repetition());
}

/// Once the null move is taken back, the scan must reach the positions before it again.
#[test]
fn unmaking_the_null_move_restores_the_scan() {
    let mut board = after("e1e2 e8e7 e2e1 e7e8 e1e2");
    let made = line(&mut board, "e8e7 e2e1 - ");
    assert!(!board.is_repetition());
    unwind(&mut board, &made[2..]);
    line(&mut board, "e7e8");
    assert!(
        board.is_repetition(),
        "P0 three times, no null move in the way"
    );
}

/// Compares the scan with a plain count over every key since the last capture or pawn move. Each
/// side takes back its own last move three times in four, because purely random games almost never
/// repeat.
#[test]
fn the_scan_agrees_with_a_literal_count_along_random_games() {
    let mut rng = support::generative::Rng::new(0x5EED);
    let mut by_tree = 0;
    let mut by_history = 0;
    let irreversible = |board: &Board, m: Move| {
        m.is_capture()
            || board
                .piece_at(m.from_sq())
                .is_some_and(|p| p.piece_type() == cadence_core::PieceType::Pawn)
    };
    for fen in support::generative::walk_seeds() {
        let mut board = Board::from_fen(&fen).expect("seed parses");
        let mut keys = vec![board.key()];
        let mut irreversible_at = 0usize;
        let mut last: [Option<Move>; 2] = [None, None];
        let mut pick = |board: &Board, rng: &mut support::generative::Rng| {
            let legal = generate_legal(board);
            if legal.is_empty() {
                return None;
            }
            let us = board.side_to_move().index();
            let reverse = last[us].map(|m| Move::new_quiet(m.to_sq(), m.from_sq()));
            let m = match reverse {
                Some(r) if rng.below(4) != 0 && legal.contains(r) => r,
                _ => legal.as_slice()[rng.below(legal.len())],
            };
            last[us] = Some(m);
            Some(m)
        };
        // Moves of the game come first, so that there is a history for the scan to reach into.
        for _ in 0..30 {
            let Some(m) = pick(&board, &mut rng) else {
                break;
            };
            if irreversible(&board, m) {
                irreversible_at = keys.len();
            }
            board.play(m);
            keys.push(board.key());
        }
        let root = keys.len() - 1;
        let mut made = 0;
        for _ in 0..40 {
            let Some(m) = pick(&board, &mut rng) else {
                break;
            };
            if irreversible(&board, m) {
                irreversible_at = keys.len();
            }
            board.make_move(m);
            made += 1;
            keys.push(board.key());
            let cur = *keys.last().expect("pushed");
            let current = keys.len() - 1;
            let mut in_tree = false;
            let mut before = 0;
            for (i, k) in keys.iter().enumerate().take(current).skip(irreversible_at) {
                if *k == cur {
                    if i >= root {
                        in_tree = true;
                    } else {
                        before += 1;
                    }
                }
            }
            let want = in_tree || before >= 2;
            assert_eq!(board.is_repetition(), want, "ply {made} from {fen}");
            by_tree += usize::from(in_tree);
            by_history += usize::from(!in_tree && before >= 2);
        }
    }
    println!("repetitions by branch: tree {by_tree}, history {by_history}");
    assert!(by_tree > 0, "the walks never repeated inside the tree");
    assert!(
        by_history > 0,
        "the walks never reached a position twice before the root and once in the tree; \
         the history branch went untested"
    );
}
