// SPDX-License-Identifier: GPL-3.0-or-later

//! `cadence datagen values` writes a file for a chunk of games, tied to it by checksum and holding
//! one value for every stored move, and `cadence datagen lines` prints the games those values
//! belong to. The chunk here is built from random legal games.

#![cfg(feature = "packed-datagen")]

mod support;

use std::process::Command;

use cadence_core::chess960::dfrc_fen;
use cadence_core::position::Board;
use cadence_core::random::Rng;
use cadence_core::{generate_legal, parse_uci};
use cadence_dataset::chunk::{
    Chunk, GameRecord, Header, KIND_UNIFORM, chunk_name, decode_move, encode_move,
};
use cadence_dataset::sha256::sha256;
use cadence_dataset::values::{HANDCRAFTED, Values, values_name};
use cadence_engine::datagen::opening::RANDOM_PLIES;
use cadence_engine::datagen::values::handcrafted;
use cadence_engine::eval::evaluate;
use cadence_engine::score;

const SEED: u64 = 0x5eed;

fn scratch(name: &str) -> support::Scratch {
    support::Scratch::new(&format!("values-{name}"))
}

fn game(rng: &mut Rng, index: u32, length: usize) -> GameRecord {
    let white = u16::try_from(rng.below(960)).expect("below 960");
    let black = u16::try_from(rng.below(960)).expect("below 960");
    let fen = dfrc_fen(u32::from(white), u32::from(black));
    let mut board = Board::from_fen(&fen).expect("a start");
    let (mut plies, mut moves) = (Vec::new(), Vec::new());
    for ply in 0..RANDOM_PLIES + length {
        let legal = generate_legal(&board);
        if legal.is_empty() {
            break;
        }
        let m = legal.as_slice()[rng.below(legal.len())];
        if ply < RANDOM_PLIES {
            plies.push(encode_move(m));
        } else {
            moves.push((encode_move(m), 0));
        }
        board.play(m);
    }
    GameRecord {
        index,
        seed: rng.next_u64(),
        kind: KIND_UNIFORM,
        white,
        black,
        plies,
        moves,
        outcome: 2,
        ending: 3,
        refused: 0,
    }
}

fn header() -> Header {
    Header {
        commit: [1; 20],
        version: "0.0.0-test".to_string(),
        target: "test".to_string(),
        features: String::new(),
        nodes: 5_000,
        screen_nodes: 5_000,
        hash_mb: 16,
        random_plies: u8::try_from(RANDOM_PLIES).expect("a byte"),
        window: 200,
        standard_share: 50,
        run_seed: SEED,
        chunk_index: 0,
        games_planned: 1_000,
        host: "test".to_string(),
        start_time: 0,
        net_sha256: [0; 32],
        modified: 0,
        cfg_sha256: [0; 32],
        stand_pat_fail_soft: 0,
        table_margins: 0,
    }
}

fn values(args: &[&str]) -> std::process::Output {
    Command::new(support::binary())
        .arg("datagen")
        .arg("values")
        .args(args)
        .output()
        .expect("runs")
}

fn lines(args: &[&str]) -> std::process::Output {
    Command::new(support::binary())
        .arg("datagen")
        .arg("lines")
        .args(args)
        .output()
        .expect("runs")
}

#[test]
fn a_chunk_s_values_are_tied_to_it_and_count_its_moves() {
    let dir = scratch("written");
    let mut rng = Rng::new(7);
    let records: Vec<GameRecord> = (0..3).map(|i| game(&mut rng, i, 40)).collect();
    let bytes = Chunk::bytes(&header(), &records).expect("a chunk");
    let name = chunk_name(SEED, 0);
    std::fs::write(dir.join(&name), &bytes).expect("writes");
    let out = dir.join("out");
    let (from, into) = (dir.display().to_string(), out.display().to_string());
    let (from, into) = (from.as_str(), into.as_str());
    let ran = values(&[from, "--what", "handcrafted", "--out", into]);
    assert!(ran.status.success(), "{ran:?}");
    let written = std::fs::read(out.join(values_name(&name))).expect("a values file");
    let read = Values::read(&written).expect("reads");
    assert_eq!(read.what, HANDCRAFTED);
    assert_eq!(read.chunk, sha256(&bytes));
    let expected: Vec<Vec<i16>> = records
        .iter()
        .map(|r| handcrafted(r).expect("replays"))
        .collect();
    assert_eq!(read.games, expected);
    assert_eq!(std::fs::read(dir.join(&name)).expect("the chunk"), bytes);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A program outside this one reads a chunk's lines and writes its values, so both must hold the
/// same games and the same moves in the same order.
#[test]
fn a_chunk_s_lines_hold_its_games_and_their_stored_moves_in_order() {
    let dir = scratch("lines");
    let mut rng = Rng::new(13);
    let records: Vec<GameRecord> = (0..3).map(|i| game(&mut rng, i, 40)).collect();
    let bytes = Chunk::bytes(&header(), &records).expect("a chunk");
    let name = chunk_name(SEED, 0);
    std::fs::write(dir.join(&name), &bytes).expect("writes");
    let from = dir.display().to_string();
    let ran = lines(&[from.as_str()]);
    assert!(ran.status.success(), "{ran:?}");
    let printed = String::from_utf8(ran.stdout).expect("text");
    let mut printed = printed.lines();
    let first = printed.next().expect("the chunk's name");
    let named = first.starts_with("# ") && first.ends_with(name.as_str());
    assert!(named, "{first}");
    for record in &records {
        let line = printed.next().expect("a line for each game");
        let (fen, moves) = line.split_once(" moves").expect("the moves");
        let mut board = Board::from_fen(fen).expect("a position");
        let moves: Vec<&str> = moves.split_whitespace().collect();
        assert_eq!(moves.len(), record.moves.len(), "{line}");
        for (uci, &(bits, _)) in moves.iter().zip(&record.moves) {
            let m = parse_uci(&generate_legal(&board), uci).expect("a legal move");
            assert_eq!(encode_move(m), bits, "{line}");
            board.play(m);
        }
    }
    assert_eq!(printed.next(), None);
    assert_eq!(lines(&[]).status.code(), Some(2));
    assert_eq!(lines(&[from.as_str(), "--out"]).status.code(), Some(2));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn another_kind_of_value_or_no_directory_is_refused() {
    let dir = scratch("refused");
    let from = dir.display().to_string();
    let from = from.as_str();
    for args in [
        &[from, "--what", "depth", "--out", "x"][..],
        &[from, "--what", "handcrafted"][..],
        &["--what", "handcrafted", "--out", "x"][..],
        &[from, "--what", "proven", "--out", "x"][..],
        &[from, "--what", "researched", "--out", "x"][..],
        &[from, "--what", "handcrafted", "--syzygy", from][..],
        &[from, "--what", "handcrafted", "--net", from, "--out", "x"][..],
        &[from, "--what", "proven", "--syzygy", from, "--out", "x"][..],
        &[from, "--what", "researched", "--nodes", "0", "--out", "x"][..],
        &[from, "--what", "proven", "--nodes", "9", "--out", "x"][..],
    ] {
        let ran = values(args);
        assert_eq!(ran.status.code(), Some(2), "{ran:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A move's value is the evaluation of the position it was played from, and the first such position
/// comes after the start and the random plies. The game is played again here by hand, so the
/// function's own replay is compared with another.
#[test]
fn a_game_s_values_are_those_of_its_positions_after_the_random_plies() {
    let mut rng = Rng::new(11);
    let record = game(&mut rng, 0, 30);
    assert_eq!(record.plies.len(), RANDOM_PLIES, "the random plies");
    let fen = dfrc_fen(u32::from(record.white), u32::from(record.black));
    let mut board = Board::from_fen(&fen).expect("a start");
    for &bits in &record.plies {
        let m = decode_move(&generate_legal(&board), bits).expect("a legal ply");
        board.play(m);
    }
    let mut expected = Vec::new();
    for &(bits, _) in &record.moves {
        expected.push(i16::try_from(score::value(evaluate(&board))).expect("a stored score"));
        let m = decode_move(&generate_legal(&board), bits).expect("a legal move");
        board.play(m);
    }
    assert_eq!(expected.len(), 30, "the game's moves");
    assert_eq!(handcrafted(&record).expect("replays"), expected);
}
