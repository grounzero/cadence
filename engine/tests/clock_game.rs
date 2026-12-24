// SPDX-License-Identifier: GPL-3.0-or-later

//! Plays games against the binary while the test keeps the clock. They have a test binary of their
//! own because cargo runs test binaries one at a time, so no other test's search competes for the
//! cores while a move is timed.

mod support;

use std::time::Instant;

use cadence_core::position::Board;
use cadence_core::{START_FEN, generate_legal, parse_uci};
use cadence_engine::time::MOVE_OVERHEAD_MS;
use support::Engine;

/// How far past half of the time left, the most the engine ever gives a move, a move may be timed.
/// A release build checks its clock about every millisecond, so this is for the pipe, the scheduler
/// and a busy test machine.
const MAX_OVERRUN_MS: u64 = 150;

/// `ended_by_board` is set when a mate, a stalemate or the fifty-move rule stopped the game before
/// its last ply.
struct Game {
    plies: u32,
    clocks: [u64; 2],
    worst_overrun_ms: u64,
    worst_round_trip_ms: u64,
    ended_by_board: bool,
}

/// The error describes the first move that ran out of time or passed the engine's limit by more
/// than [`MAX_OVERRUN_MS`]. An `isready` round trip is timed just before each move and taken off
/// its time, so a slow pipe is excused and slow thinking is not.
fn play_on_the_clock(start: &str) -> Result<Game, String> {
    let mut e = Engine::spawn();
    let mut board = Board::from_fen(start).unwrap();
    let mut moves: Vec<String> = Vec::new();
    let mut time = [1000u64, 1000u64];
    let inc = 20u64;
    let mut plies = 0;
    let mut max_overrun_ms = 0u64;
    let mut max_round_trip_ms = 0u64;
    let mut ended_by_board = false;
    while plies < 120 {
        let legal = generate_legal(&board);
        if legal.is_empty() || board.halfmove_clock() >= 100 {
            ended_by_board = true;
            break;
        }
        let us = board.side_to_move().index();
        e.send(&format!("position fen {start} moves {}", moves.join(" ")));
        e.sync();
        let asked = Instant::now();
        e.sync();
        let round_trip = u64::try_from(asked.elapsed().as_millis()).unwrap();
        max_round_trip_ms = max_round_trip_ms.max(round_trip);
        let start = Instant::now();
        e.send(&format!(
            "go wtime {} btime {} winc {inc} binc {inc}",
            time[0], time[1]
        ));
        let lines = e.read_until("bestmove ");
        let timed = u64::try_from(start.elapsed().as_millis()).unwrap();
        let spent = timed.saturating_sub(round_trip);
        let mv = lines
            .last()
            .unwrap()
            .strip_prefix("bestmove ")
            .unwrap()
            .to_string();
        let m = parse_uci(&legal, &mv).unwrap_or_else(|| panic!("illegal bestmove {mv}"));
        if spent >= time[us] {
            e.quit();
            return Err(format!(
                "ply {plies}: {timed} ms timed, less a {round_trip} ms round trip, with {} ms on \
                 the clock",
                time[us]
            ));
        }
        // As in `cadence_engine::time::budget`, which gives a move at most half of what is left
        // after the overhead.
        let cap = time[us].saturating_sub(MOVE_OVERHEAD_MS) / 2;
        max_overrun_ms = max_overrun_ms.max(spent.saturating_sub(cap));
        if spent > cap + MAX_OVERRUN_MS {
            e.quit();
            return Err(format!(
                "ply {plies}: {timed} ms timed, less a {round_trip} ms round trip, against a cap \
                 of {cap} ms"
            ));
        }
        time[us] = time[us] - spent + inc;
        board.play(m);
        moves.push(mv);
        plies += 1;
    }
    e.quit();
    Ok(Game {
        plies,
        clocks: time,
        worst_overrun_ms: max_overrun_ms,
        worst_round_trip_ms: max_round_trip_ms,
        ended_by_board,
    })
}

/// A busy machine can hold up a single move, so a game that fails on time is played once more, and
/// only a second failure counts.
fn played_on_the_clock(start: &str) -> Game {
    let game = play_on_the_clock(start).unwrap_or_else(|first| {
        println!("{first}; playing the game again");
        play_on_the_clock(start).unwrap_or_else(|second| panic!("{first}, and again {second}"))
    });
    let Game {
        plies,
        clocks,
        worst_overrun_ms,
        worst_round_trip_ms,
        ended_by_board,
    } = &game;
    println!(
        "{plies} plies, clocks {clocks:?}, worst overrun {worst_overrun_ms} ms past the cap, \
         longest round trip excused {worst_round_trip_ms} ms"
    );
    println!("ended by the board: {ended_by_board}");
    game
}

/// Forty plies are enough to have spent the starting clock, and a game that the board ended sooner
/// was still played out. A move over its time has already failed the test before this.
fn assert_played_out(game: &Game) {
    assert!(
        game.plies >= 40 || game.ended_by_board,
        "only {} plies, and the board did not end the game",
        game.plies
    );
}

#[test]
fn a_game_on_the_clock_never_runs_out_of_time() {
    assert_played_out(&played_on_the_clock(START_FEN));
}

/// White mates in two moves here, so the game ends long before forty plies and must still pass.
#[test]
fn a_game_the_board_ends_early_passes_on_the_clock() {
    assert_played_out(&played_on_the_clock("7k/8/5K2/8/8/8/8/Q7 w - - 0 1"));
}
