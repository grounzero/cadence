// SPDX-License-Identifier: GPL-3.0-or-later

//! However the search chooses a move, that move must be legal. These tests check it against the
//! move generator, and `tests/uci.rs` tests how the move is printed.

mod support;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cadence_core::position::Board;
use cadence_core::{Move, START_FEN, generate_legal};
use cadence_engine::position::Position;
use cadence_engine::search::Limits;
use support::{Rng, table};

fn best(board: &mut Position, limits: Limits) -> Move {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut sink = Vec::new();
    support::search(limits, &stop, &tt).run(board, &mut sink)
}

fn assert_legal(fen: &str, m: Move) {
    let board = Board::from_fen(fen).expect("fen parses");
    let legal = generate_legal(&board);
    assert!(
        legal.contains(m),
        "{m:?} is not legal in {fen}; legal: {:?}",
        legal.as_slice()
    );
}

#[test]
fn the_search_returns_a_legal_move_from_every_corpus_position() {
    for fen in support::corpus_fens() {
        let mut board = Position::new(Board::from_fen(&fen).expect("corpus fen parses"));
        if generate_legal(&board).is_empty() {
            continue;
        }
        let m = best(&mut board, Limits::depth(1));
        assert_legal(&fen, m);
        // The search makes and unmakes moves on this board, so it must leave it as it found it.
        assert_eq!(
            board.to_fen(cadence_core::FenStyle::Shredder),
            fen_normalised(&fen)
        );
        assert_eq!(board.ply(), 0);
    }
}

/// Some FENs in the corpus write castling as `KQkq`, but in this style the board names the rooks'
/// files, as in `HAha`.
fn fen_normalised(fen: &str) -> String {
    Board::from_fen(fen)
        .expect("fen parses")
        .to_fen(cadence_core::FenStyle::Shredder)
}

#[test]
fn the_search_returns_a_legal_move_along_random_games() {
    let mut seeds: Vec<String> = vec![START_FEN.to_string()];
    seeds.extend(support::dfrc_arrays().into_iter().map(|(_, _, f)| f));
    let mut positions = 0;
    for (i, fen) in seeds.iter().enumerate() {
        let mut board = Position::new(Board::from_fen(fen).expect("fen parses"));
        let mut rng = Rng::new(0xBE57 + i as u64);
        for _ in 0..120 {
            let legal = generate_legal(&board);
            if legal.is_empty() {
                break;
            }
            let m = best(&mut board, Limits::depth(1));
            assert!(legal.contains(m), "{m:?} is not legal in {board:?}");
            positions += 1;
            // Plays a random move and not the one found, so the positions reached do not depend on
            // the search.
            board.play(legal.as_slice()[rng.below(legal.len())]);
        }
    }
    assert!(positions > 1000, "only {positions} positions searched");
}

#[test]
fn the_search_returns_null_when_there_is_no_legal_move() {
    for fen in [
        "7k/6Q1/6K1/8/8/8/8/8 b - - 0 1", // mated
        "7k/8/6Q1/8/8/8/8/7K b - - 0 1",  // stalemated
        "rnb1kbnr/pppp1ppp/8/4p3/6Pq/5P2/PPPPP2P/RNBQKBNR w KQkq - 1 3", // fool's mate
    ] {
        let mut board = Position::new(Board::from_fen(fen).expect("fen parses"));
        assert!(generate_legal(&board).is_empty(), "{fen} has legal moves");
        assert_eq!(best(&mut board, Limits::depth(1)), Move::NULL, "{fen}");
    }
}

#[test]
fn the_search_is_a_function_of_the_position() {
    for fen in support::standard_fens() {
        let mut a = Position::new(Board::from_fen(&fen).expect("fen parses"));
        let mut b = Position::new(Board::from_fen(&fen).expect("fen parses"));
        let first = best(&mut a, Limits::depth(1));
        let second = best(&mut b, Limits::depth(1));
        assert_eq!(first, second, "{fen}");
        // The first search must leave nothing on the board that changes a second one.
        assert_eq!(best(&mut a, Limits::depth(1)), first, "{fen}");
    }
}

#[test]
fn a_raised_stop_flag_returns_a_legal_move_at_once() {
    let fen = support::standard_fen("kiwipete");
    let mut board = Position::new(Board::from_fen(&fen).expect("kiwipete parses"));
    let stop = AtomicBool::new(true);
    let mut sink = Vec::new();
    let start = Instant::now();
    let tt = table();
    let m = support::search(Limits::infinite(), &stop, &tt).run(&mut board, &mut sink);
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_legal(&fen, m);
}

#[test]
fn infinite_waits_for_stop() {
    let fen = support::standard_fen("kiwipete");
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let worker = {
        let stop = stop.clone();
        let fen = fen.clone();
        std::thread::spawn(move || {
            let mut board = Position::new(Board::from_fen(&fen).expect("kiwipete parses"));
            let mut sink = Vec::new();
            let tt = table();
            support::search(Limits::infinite(), &stop, &tt).run(&mut board, &mut sink)
        })
    };
    std::thread::sleep(Duration::from_millis(200));
    assert!(!worker.is_finished(), "infinite returned without stop");
    stop.store(true, Ordering::Relaxed);
    let m = worker.join().expect("search thread");
    assert_legal(&fen, m);
}

#[test]
fn limits_parse_every_go_token() {
    let l = Limits::parse("wtime 1000 btime 2000 winc 10 binc 20 movestogo 30".split_whitespace());
    assert_eq!(l.time, [Some(1000), Some(2000)]);
    assert_eq!(l.inc, [Some(10), Some(20)]);
    assert_eq!(l.movestogo, Some(30));
    assert_eq!(l.depth, None);
    assert!(!l.infinite);
    assert_eq!(l.clock(cadence_core::Colour::White), Some((1000, 10)));
    assert_eq!(l.clock(cadence_core::Colour::Black), Some((2000, 20)));

    let l = Limits::parse("depth 7".split_whitespace());
    assert_eq!(l, Limits::depth(7));
    let l = Limits::parse("movetime 250".split_whitespace());
    assert_eq!(l.movetime, Some(250));
    let l = Limits::parse("nodes 12345".split_whitespace());
    assert_eq!(l.nodes, Some(12345));
    let l = Limits::parse("infinite".split_whitespace());
    assert_eq!(l, Limits::infinite());
    assert_eq!(Limits::parse("".split_whitespace()), Limits::default());
    // `winc` is not given, so `clock` takes the increment as zero.
    let l = Limits::parse("wtime 500".split_whitespace());
    assert_eq!(l.clock(cadence_core::Colour::White), Some((500, 0)));
    assert_eq!(l.clock(cadence_core::Colour::Black), None);
    // `go` reads the moves after `searchmoves` elsewhere, so here they are skipped like any unknown
    // word.
    let l = Limits::parse("ponder searchmoves e2e4 d2d4 mate 3 depth 4 frob".split_whitespace());
    assert_eq!(l.depth, Some(4));
    assert_eq!(l.mate, Some(3));
    let l = Limits::parse("depth".split_whitespace());
    assert_eq!(l, Limits::default());
    let l = Limits::parse("depth x movetime 10".split_whitespace());
    assert_eq!(l.depth, None);
    assert_eq!(l.movetime, Some(10));
}

/// A `go` that names only this limit would search without end if the value were read as no limit,
/// so a value too large for an `i64` is read as the largest one.
#[test]
fn a_limit_past_i64_max_reads_as_i64_max() {
    let max = i64::MAX.unsigned_abs();
    for value in [
        i64::MAX.to_string(),
        (i128::from(i64::MAX) + 1).to_string(),
        u64::MAX.to_string(),
    ] {
        let line = format!(
            "wtime {value} btime {value} winc {value} binc {value} movestogo {value} \
             depth {value} nodes {value} mate {value} movetime {value}"
        );
        let l = Limits::parse(line.split_whitespace());
        assert_eq!(l.time, [Some(max); 2], "{value}");
        assert_eq!(l.inc, [Some(max); 2], "{value}");
        assert_eq!(l.nodes, Some(max), "{value}");
        assert_eq!(l.movetime, Some(max), "{value}");
        for small in [l.depth, l.movestogo, l.mate] {
            assert_eq!(small, Some(u32::MAX), "{value}");
        }
    }
}

/// A negative value is read as 0, and one too small for an `i64` must be too: read as no limit, it
/// would let the search run on.
#[test]
fn a_limit_below_i64_min_reads_as_zero() {
    let value = (i128::from(i64::MIN) - 1).to_string();
    let line = format!("wtime {value} movetime {value} depth {value}");
    let l = Limits::parse(line.split_whitespace());
    assert_eq!(l.time[0], Some(0));
    assert_eq!(l.movetime, Some(0));
    assert_eq!(l.depth, Some(0));
}
