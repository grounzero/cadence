// SPDX-License-Identifier: GPL-3.0-or-later

//! `cadence-tools convert` on datasets built here from random legal games: what it refuses before
//! reading a record, what each filter keeps, how it splits and shuffles, and what it publishes.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use cadence_core::chess960::dfrc_fen;
use cadence_core::position::Board;
use cadence_core::random::Rng;
use cadence_core::{Square, generate_legal, parse_uci};
use cadence_dataset::chunk::{Chunk, GameRecord, Header, NO_SCORE, chunk_name, encode_move};
use cadence_dataset::constants::{DECIDED_BOUND, FIRST_PLY, LAST_PLY, MATE_BOUND, RANDOM_PLIES};
use cadence_dataset::sha256::{hex, sha256};
use cadence_dataset::trainer::{DRAW, LOSS, RECORD_LEN, WIN, encode};
use cadence_dataset::values::{
    DECIDED_LOSS, DECIDED_WIN, HANDCRAFTED, PROVEN, RESEARCHED, UNPROVEN, UNSEARCHED, Values,
    values_name,
};

/// One fault planted in a dataset directory.
type Fault = fn(&Path);

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cadence-convert-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

/// A legal game: its arrays by kind, random plies, then up to `length` random moves with scores
/// drawn small, and now and then none, a mate or an exact zero.
fn game(rng: &mut Rng, index: u32, kind: u8, length: usize) -> GameRecord {
    let (white, black) = if kind == 1 {
        (518, 518)
    } else {
        (rng.below(960) as u16, rng.below(960) as u16)
    };
    let mut board =
        Board::from_fen(&dfrc_fen(u32::from(white), u32::from(black))).expect("a start");
    let mut plies = Vec::new();
    for _ in 0..RANDOM_PLIES {
        let legal = generate_legal(&board);
        let m = legal.as_slice()[rng.below(legal.len())];
        plies.push(encode_move(m));
        board.play(m);
    }
    let mut moves = Vec::new();
    for _ in 0..length {
        let legal = generate_legal(&board);
        if legal.is_empty() {
            break;
        }
        let m = legal.as_slice()[rng.below(legal.len())];
        let score = match rng.below(20) {
            0 => NO_SCORE,
            1 => MATE_BOUND + 10,
            2 => 0,
            _ => i16::try_from(rng.below(600)).expect("below 600") - 300,
        };
        moves.push((encode_move(m), score));
        board.play(m);
    }
    GameRecord {
        index,
        seed: rng.next_u64(),
        kind,
        white,
        black,
        plies,
        moves,
        outcome: (index % 3) as u8,
        ending: 3,
        refused: 0,
    }
}

fn header(run_seed: u64, chunk_index: u32) -> Header {
    Header {
        commit: [1; 20],
        version: "0.0.0-test".to_string(),
        target: "test".to_string(),
        features: String::new(),
        nodes: 5_000,
        screen_nodes: 5_000,
        hash_mb: 16,
        random_plies: RANDOM_PLIES as u8,
        window: 200,
        standard_share: 50,
        run_seed,
        chunk_index,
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

/// Chunks with their sidecars and a manifest listing them, as `datagen verify --manifest` writes it.
fn dataset(dir: &Path, run_seed: u64, chunks: &[Vec<GameRecord>]) -> PathBuf {
    std::fs::create_dir_all(dir).expect("a dataset directory");
    let mut rows = String::new();
    for (i, records) in chunks.iter().enumerate() {
        let index = u32::try_from(i).expect("an index");
        let name = chunk_name(run_seed, index);
        let bytes = Chunk::bytes(&header(run_seed, index), records).expect("a chunk");
        let digest = hex(&sha256(&bytes));
        std::fs::write(dir.join(&name), &bytes).expect("writes");
        std::fs::write(
            dir.join(format!("{name}.sha256")),
            format!("{digest}  {name}\n"),
        )
        .expect("writes");
        let _ = writeln!(rows, "{name}\t{digest}\t{}\t0\t0\t0", records.len());
    }
    let manifest = dir.join("MANIFEST.tsv");
    let text = format!(
        "# cadence dataset manifest\ncommit\t{}\nversion\t0.0.0-test\nnodes\t5000\nscreen-nodes\t5000\n\
         hash\t16\nrandom-plies\t{RANDOM_PLIES}\nwindow\t200\nstandard-share\t50\n\
         chunk-games\t1000\nrun-seeds\t{run_seed:016x}\n\
         chunk\tsha256\tgames\tplies\tuniform\tstandard\n{rows}",
        hex(&[1; 20])
    );
    std::fs::write(&manifest, text).expect("writes");
    manifest
}

fn games(seed: u64, count: u32, kind: impl Fn(u32) -> u8) -> Vec<GameRecord> {
    let mut rng = Rng::new(seed);
    (0..count).map(|i| game(&mut rng, i, kind(i), 60)).collect()
}

/// Whether it succeeded, its stdout and stderr, and the units published under `out`.
fn convert(manifests: &[&Path], out: &Path, extra: &[&str]) -> (bool, String, Vec<PathBuf>) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cadence-tools"));
    command.arg("convert");
    for m in manifests {
        command.arg("--manifest").arg(m);
    }
    let output = command
        .arg("--out")
        .arg(out)
        .args(extra)
        .output()
        .expect("runs");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let units = std::fs::read_dir(out).map_or_else(
        |_| Vec::new(),
        |dir| dir.map(|e| e.expect("an entry").path()).collect(),
    );
    (output.status.success(), text, units)
}

fn records(path: &Path) -> Vec<Vec<u8>> {
    let bytes = std::fs::read(path).expect("reads");
    assert_eq!(bytes.len() % RECORD_LEN, 0, "a whole number of records");
    bytes.chunks(RECORD_LEN).map(<[u8]>::to_vec).collect()
}

/// The same seed gives the same bytes and the same unit; another seed the same positions in
/// another order.
#[test]
fn the_shuffle_seed_decides_the_order_and_nothing_else() {
    let dir = scratch("seed");
    let manifest = dataset(
        &dir.join("data"),
        7,
        &[games(1, 12, |_| 0), games(2, 12, |i| u8::from(i % 3 == 0))],
    );
    let (a, b, c) = (dir.join("a"), dir.join("b"), dir.join("c"));
    let (ok_a, text, units_a) = convert(&[&manifest], &a, &["--shuffle-seed", "1"]);
    let (ok_b, _, units_b) = convert(&[&manifest], &b, &["--shuffle-seed", "1"]);
    let (ok_c, _, units_c) = convert(&[&manifest], &c, &["--shuffle-seed", "2"]);
    assert!(ok_a && ok_b && ok_c, "{text}");
    let (unit_a, unit_b, unit_c) = (&units_a[0], &units_b[0], &units_c[0]);
    assert_eq!(unit_a.file_name(), unit_b.file_name());
    let train_a = records(&unit_a.join("train.bin"));
    assert_eq!(train_a, records(&unit_b.join("train.bin")));
    let mut sorted_a = train_a.clone();
    let mut sorted_c = records(&unit_c.join("train.bin"));
    assert_ne!(train_a, sorted_c, "another seed gave the same order");
    sorted_a.sort();
    sorted_c.sort();
    assert_eq!(sorted_a, sorted_c);
    let manifest_text = std::fs::read_to_string(unit_a.join("MANIFEST.tsv")).expect("a manifest");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        manifest_text.contains("shuffle-seed\t0000000000000001"),
        "{manifest_text}"
    );
    assert!(
        text.contains("  not examined: the trainer's own reading"),
        "{text}"
    );
    assert_eq!(
        text.contains("  not examined: each published name's durability"),
        cfg!(not(unix)),
        "{text}"
    );
}

/// What each filter drops is counted in the order the converter applies them, and what is left is
/// what the outputs hold; the holdout is every tenth game by its number in the run.
#[test]
fn every_position_is_counted_by_the_filter_that_dropped_it() {
    let dir = scratch("filters");
    let chunk = games(3, 20, |_| 0);
    let manifest = dataset(&dir.join("data"), 9, std::slice::from_ref(&chunk));
    let (ok, text, units) = convert(&[&manifest], &dir.join("out"), &["--shuffle-seed", "5"]);
    assert!(ok, "{text}");
    let (train, holdout) = (
        records(&units[0].join("train.bin")),
        records(&units[0].join("holdout.bin")),
    );
    let _ = std::fs::remove_dir_all(&dir);
    let mut want = [0_usize; 7];
    let (mut kept_train, mut kept_holdout) = (0, 0);
    for record in &chunk {
        let mut board =
            Board::from_fen(&dfrc_fen(u32::from(record.white), u32::from(record.black)))
                .expect("a start");
        for &bits in &record.plies {
            board.play(
                cadence_dataset::chunk::decode_move(&generate_legal(&board), bits).expect("legal"),
            );
        }
        for (ply, &(bits, score)) in record.moves.iter().enumerate() {
            let m =
                cadence_dataset::chunk::decode_move(&generate_legal(&board), bits).expect("legal");
            let slot = if !(FIRST_PLY..=LAST_PLY).contains(&ply) {
                0
            } else if board.in_check() {
                1
            } else if m.is_noisy() {
                2
            } else if score == NO_SCORE {
                3
            } else if score.unsigned_abs() >= DECIDED_BOUND.unsigned_abs() {
                4
            } else if record.index % 10 == 0 {
                kept_holdout += 1;
                5
            } else {
                kept_train += 1;
                6
            };
            want[slot] += 1;
            board.play(m);
        }
    }
    let line = format!(
        "uniform outside-plies-{FIRST_PLY}-{LAST_PLY} {} in-check {} noisy {} no-score {} mate {}",
        want[0], want[1], want[2], want[3], want[4]
    );
    assert!(text.contains(&line), "{line}\n{text}");
    assert_eq!((train.len(), holdout.len()), (kept_train, kept_holdout));
    assert!(
        want[3] > 0 && want[4] > 0,
        "no planted no-score or mate reached the window"
    );
}

/// The report's rows by output bucket and by piece count are the kept positions and the three
/// filters' drops, recounted here from the games.
#[test]
fn the_kept_and_the_dropped_are_counted_by_piece_count_and_result() {
    let dir = scratch("pieces");
    let chunk = games(4, 30, |_| 0);
    let manifest = dataset(&dir.join("data"), 11, std::slice::from_ref(&chunk));
    let (ok, text, _) = convert(&[&manifest], &dir.join("out"), &["--shuffle-seed", "5"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "{text}");
    let (mut kept, mut dropped, mut magnitudes) = ([[0_u64; 3]; 33], [[0_u64; 3]; 33], [0_u64; 33]);
    for record in &chunk {
        let mut board =
            Board::from_fen(&dfrc_fen(u32::from(record.white), u32::from(record.black)))
                .expect("a start");
        for &bits in &record.plies {
            board.play(
                cadence_dataset::chunk::decode_move(&generate_legal(&board), bits).expect("legal"),
            );
        }
        for (ply, &(bits, score)) in record.moves.iter().enumerate() {
            let m =
                cadence_dataset::chunk::decode_move(&generate_legal(&board), bits).expect("legal");
            let pieces = board.occupied().count() as usize;
            let white = board.side_to_move() == cadence_core::Colour::White;
            // Win, draw, loss for the mover, from the record's result for White.
            let column = match (record.outcome, white) {
                (2, _) => 1,
                (0, true) | (1, false) => 0,
                _ => 2,
            };
            if !(FIRST_PLY..=LAST_PLY).contains(&ply) {
            } else if board.in_check() {
                dropped[pieces][0] += 1;
            } else if m.is_noisy() {
                dropped[pieces][1] += 1;
            } else if score == NO_SCORE {
            } else if score.unsigned_abs() >= DECIDED_BOUND.unsigned_abs() {
                dropped[pieces][2] += 1;
            } else {
                kept[pieces][column] += 1;
                magnitudes[pieces] += u64::from(score.unsigned_abs());
            }
            board.play(m);
        }
    }
    let triple = |r: &[u64; 3]| format!("{} {} {}", r[0], r[1], r[2]);
    let exact: Vec<String> = kept[2..].iter().map(triple).collect();
    let line = format!(
        "  uniform kept by pieces from 2 to 32, as win draw loss for the mover: {}\n",
        exact.join("; ")
    );
    assert!(text.contains(&line), "{line}\n{text}");
    let (mut by_bucket, mut drops) = (Vec::new(), Vec::new());
    for rows in [2..6, 6..10, 10..14, 14..18, 18..22, 22..26, 26..30, 30..33] {
        let (mut r, mut d, mut sum) = ([0_u64; 3], [0_u64; 3], 0);
        for p in rows {
            for i in 0..3 {
                r[i] += kept[p][i];
                d[i] += dropped[p][i];
            }
            sum += magnitudes[p];
        }
        let n: u64 = r.iter().sum();
        by_bucket.push(format!(
            "{} {}",
            triple(&r),
            sum.checked_div(n).unwrap_or(0)
        ));
        drops.push(triple(&d));
    }
    let line = format!(
        "  uniform kept by output bucket of 4 pieces from 2, as win draw loss for the mover and \
         mean score magnitude: {}\n",
        by_bucket.join("; ")
    );
    assert!(text.contains(&line), "{line}\n{text}");
    let line = format!(
        "  uniform dropped by output bucket, as in-check noisy mate: {}\n",
        drops.join("; ")
    );
    assert!(text.contains(&line), "{line}\n{text}");
    let all: u64 = kept.iter().flatten().sum();
    let decisive: u64 = kept.iter().map(|r| r[0] + r[2]).sum();
    assert!(
        all > decisive && decisive > 0 && dropped.iter().flatten().sum::<u64>() > 0,
        "the games planted no draw, no decisive result or no drop"
    );
}

/// Before any record is read, each listing fault is refused naming the file, and nothing is
/// published.
#[test]
fn a_dataset_that_disagrees_with_its_manifest_is_refused() {
    let faults: [(&str, &str, Fault); 5] = [
        ("unlisted", "not in its manifest", |d| {
            std::fs::write(d.join("extra.cdg"), b"").expect("writes");
        }),
        ("missing", "is listed and missing", |d| {
            std::fs::remove_file(d.join(chunk_name(11, 0))).expect("removes");
        }),
        ("manifest", "and the manifest says", |d| {
            let m = d.join("MANIFEST.tsv");
            let text = std::fs::read_to_string(&m).expect("reads");
            let row = text.lines().last().expect("a row").to_string();
            let mut fields: Vec<&str> = row.split('\t').collect();
            let flipped = fields[1].replacen(
                &fields[1][..1],
                if &fields[1][..1] == "0" { "1" } else { "0" },
                1,
            );
            fields[1] = &flipped;
            std::fs::write(&m, text.replace(&row, &fields.join("\t"))).expect("writes");
        }),
        ("no-sidecar", ".sha256 is missing", |d| {
            std::fs::remove_file(d.join(format!("{}.sha256", chunk_name(11, 0)))).expect("removes");
        }),
        ("sidecar", "its sidecar says", |d| {
            let side = d.join(format!("{}.sha256", chunk_name(11, 0)));
            std::fs::write(&side, format!("{}  x\n", "0".repeat(64))).expect("writes");
        }),
    ];
    for (name, want, fault) in faults {
        let dir = scratch(&format!("refused-{name}"));
        let data = dir.join("data");
        let manifest = dataset(&data, 11, &[games(4, 5, |_| 0)]);
        fault(&data);
        let out = dir.join("out");
        let (ok, text, units) = convert(&[&manifest], &out, &["--shuffle-seed", "1"]);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!ok, "{name}: converted");
        assert!(text.contains(want), "{name}: {text}");
        assert_eq!(units, [] as [PathBuf; 0], "{name}: published");
    }
}

/// A chunk listed in two datasets, or a game copied between them, is the same data twice.
#[test]
fn the_same_chunk_or_game_twice_is_refused() {
    let dir = scratch("twice");
    let chunk = games(5, 6, |_| 0);
    let first = dataset(&dir.join("one"), 21, std::slice::from_ref(&chunk));
    let same_chunk = dataset(&dir.join("two"), 21, &[games(6, 6, |_| 0)]);
    let mut copied = games(7, 6, |_| 0);
    copied[2] = chunk[2].clone();
    let same_game = dataset(&dir.join("three"), 22, &[copied]);
    let (ok_chunk, chunk_text, _) = convert(
        &[&first, &same_chunk],
        &dir.join("a"),
        &["--shuffle-seed", "1"],
    );
    let (ok_game, game_text, _) = convert(
        &[&first, &same_game],
        &dir.join("b"),
        &["--shuffle-seed", "1"],
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        !ok_chunk && chunk_text.contains("carry run seed"),
        "{chunk_text}"
    );
    assert!(
        !ok_game && game_text.contains("is the same game as"),
        "{game_text}"
    );
}

/// A game drawn again from another seed, as the standard start's random plies can be by chance, is
/// kept once and counted; past one in a thousand of a kind the conversion refuses.
#[test]
fn a_game_repeated_from_another_seed_is_kept_once() {
    let dir = scratch("repeated");
    let first = games(8, 1_000, |_| 1);
    let mut second = games(9, 1_000, |_| 1);
    let mut again = first[3].clone();
    again.index = 5;
    again.seed ^= 1;
    second[5] = again;
    let manifest = dataset(&dir.join("one"), 31, &[first.clone(), second]);
    let (ok, text, units) = convert(&[&manifest], &dir.join("a"), &["--shuffle-seed", "1"]);
    let report = units
        .first()
        .map(|u| std::fs::read_to_string(u.join("report.txt")).expect("a report"));
    let mut few = games(10, 6, |_| 1);
    let mut twice = few[1].clone();
    twice.index = 4;
    twice.seed ^= 1;
    few[4] = twice;
    let refused = dataset(&dir.join("two"), 32, &[few]);
    let (ok_few, few_text, _) = convert(&[&refused], &dir.join("b"), &["--shuffle-seed", "1"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "{text}");
    let report = report.expect("a unit");
    assert!(
        report.contains(
            "standard games repeating an earlier game from another seed, dropped: 1 of 2000"
        ),
        "{report}"
    );
    assert!(report.contains("  standard games 1999 "), "{report}");
    assert!(
        !ok_few && few_text.contains("1 of 6 standard games repeat an earlier game"),
        "{few_text}"
    );
}

/// The share asked is met exactly by dropping games of the more common kind.
#[test]
fn the_standard_share_is_met_exactly() {
    let dir = scratch("share");
    let manifest = dataset(
        &dir.join("data"),
        31,
        &[games(8, 40, |i| u8::from(i % 4 == 0))],
    );
    let (ok, text, _) = convert(
        &[&manifest],
        &dir.join("out"),
        &["--shuffle-seed", "1", "--standard-share", "50"],
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "{text}");
    assert!(
        text.contains("uniform games 10 ") && text.contains("standard games 10 "),
        "{text}"
    );
}

/// A holdout game that shares a position with a training game is counted.
#[test]
fn a_holdout_position_also_in_training_is_counted() {
    let dir = scratch("overlap");
    let mut chunk = games(9, 2, |_| 0);
    let mut twin = chunk[0].clone();
    twin.index = 1;
    twin.seed = chunk[1].seed;
    twin.moves.truncate(FIRST_PLY + 3);
    let mut rng = Rng::new(99);
    let mut board =
        Board::from_fen(&dfrc_fen(u32::from(twin.white), u32::from(twin.black))).expect("a start");
    for &bits in twin.plies.iter().chain(twin.moves.iter().map(|(m, _)| m)) {
        board.play(
            cadence_dataset::chunk::decode_move(&generate_legal(&board), bits).expect("legal"),
        );
    }
    for _ in 0..10 {
        let legal = generate_legal(&board);
        if legal.is_empty() {
            break;
        }
        let m = legal.as_slice()[rng.below(legal.len())];
        twin.moves.push((encode_move(m), 5));
        board.play(m);
    }
    chunk[1] = twin;
    let manifest = dataset(&dir.join("data"), 41, &[chunk]);
    let (ok, text, _) = convert(&[&manifest], &dir.join("out"), &["--shuffle-seed", "1"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "{text}");
    let line = text
        .lines()
        .find(|l| l.starts_with("holdout positions whose key"))
        .expect("a count");
    let count: u64 = line
        .rsplit(' ')
        .next()
        .and_then(|n| n.parse().ok())
        .expect("a number");
    assert!(count > 0, "{text}");
}

/// A game longer than the search's stack is read whole, its plies past the window counted.
#[test]
fn a_game_longer_than_the_search_stack_is_read_whole() {
    let dir = scratch("long");
    let mut rng = Rng::new(31);
    let long = (0..64)
        .map(|_| game(&mut rng, 0, 0, 300))
        .find(|g| g.moves.len() == 300)
        .expect("a random game that lasts 300 moves");
    let trained = game(&mut rng, 1, 1, 60);
    let manifest = dataset(&dir.join("data"), 31, &[vec![long, trained]]);
    let (ok, text, _) = convert(&[&manifest], &dir.join("out"), &["--shuffle-seed", "3"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "{text}");
    assert!(text.contains("uniform games 1 visited 300 "), "{text}");
    let outside = 300 - (LAST_PLY + 1 - FIRST_PLY);
    assert!(
        text.contains(&format!(
            "uniform outside-plies-{FIRST_PLY}-{LAST_PLY} {outside} "
        )),
        "{text}"
    );
}

/// The Italian opening's eight plies, quiet moves to ply 8, then Bxe6 fxe6 and two quiet moves.
const PLIES: [&str; 8] = [
    "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5", "c2c3", "g8f6",
];
const MOVES: [&str; 12] = [
    "d2d3", "d7d6", "b1d2", "c8e6", "h2h3", "h7h6", "a2a4", "a7a6", "c4e6", "f7e6", "d1e2", "d8d7",
];

/// The filter reads the move played from a position, not the one that reached it: before Bxe6 and
/// before fxe6 is dropped, and after fxe6, reached by a capture and left by a quiet move, is kept.
#[test]
fn a_position_is_judged_by_the_move_played_from_it() {
    let mut board = Board::from_fen(&dfrc_fen(518, 518)).expect("the start");
    let mut plies = Vec::new();
    for text in PLIES {
        let m = parse_uci(&generate_legal(&board), text).expect("legal");
        plies.push(encode_move(m));
        board.play(m);
    }
    let (mut moves, mut before) = (Vec::new(), Vec::new());
    for (ply, text) in MOVES.iter().enumerate() {
        let m = parse_uci(&generate_legal(&board), text).expect("legal");
        let score = i16::try_from(10 * ply + 1).expect("small");
        assert!(!board.in_check(), "ply {ply} is in check");
        before.push((m.is_noisy(), encode(&board, score, DRAW)));
        moves.push((encode_move(m), score));
        board.play(m);
    }
    let scripted = GameRecord {
        index: 1,
        seed: 7,
        kind: 1,
        white: 518,
        black: 518,
        plies,
        moves,
        outcome: 2,
        ending: 3,
        refused: 0,
    };
    let mut chunk = games(51, 1, |_| 0);
    chunk.push(scripted);
    let dir = scratch("judged");
    let manifest = dataset(&dir.join("data"), 51, &[chunk]);
    let (ok, text, units) = convert(&[&manifest], &dir.join("out"), &["--shuffle-seed", "1"]);
    let train = units.first().map(|u| records(&u.join("train.bin")));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "{text}");
    let train = train.expect("a unit");
    let kept = |ply: usize| train.contains(&before[ply].1.to_vec());
    assert_eq!(
        (8..12).map(|ply| before[ply].0).collect::<Vec<_>>(),
        [true, true, false, false],
        "Bxe6 and fxe6 are captures and the two after them are not"
    );
    assert!(!kept(8), "kept the position Bxe6 is played from");
    assert!(!kept(9), "kept the position fxe6 is played from");
    assert!(
        kept(10),
        "dropped the position fxe6 reached, left by a quiet move"
    );
    assert!(kept(11), "dropped a quiet position");
}

/// A game from the standard start, its random plies and moves given as UCI, each move scored 5.
fn scripted(index: u32, plies: &[&str], moves: &[&str]) -> GameRecord {
    let mut board = Board::from_fen(&dfrc_fen(518, 518)).expect("the start");
    let mut play = |text: &str| {
        let m = parse_uci(&generate_legal(&board), text).expect("legal");
        board.play(m);
        encode_move(m)
    };
    let plies = plies.iter().map(|t| play(t)).collect();
    let moves = moves.iter().map(|t| (play(t), 5)).collect();
    GameRecord {
        index,
        seed: u64::from(index),
        kind: 1,
        white: 518,
        black: 518,
        plies,
        moves,
        outcome: 2,
        ending: 3,
        refused: 0,
    }
}

/// `--every 0` would hold out nothing and `--every 1` would train on nothing, so both are refused
/// and nothing is published.
#[test]
fn an_every_below_two_is_refused() {
    let dir = scratch("every");
    let manifest = dataset(&dir.join("data"), 61, &[games(61, 12, |_| 0)]);
    let tried: Vec<_> = ["0", "1"]
        .iter()
        .map(|every| {
            let out = dir.join(format!("out-{every}"));
            let args = ["--shuffle-seed", "1", "--every", every];
            (*every, convert(&[&manifest], &out, &args))
        })
        .collect();
    let _ = std::fs::remove_dir_all(&dir);
    for (every, (ok, text, units)) in tried {
        assert!(!ok && units.is_empty(), "--every {every} published: {text}");
        assert!(text.contains(&format!("--every {every} ")), "{text}");
    }
}

/// A conversion that would publish no validation position, or no training position, is refused
/// and publishes nothing.
#[test]
fn an_empty_training_or_validation_output_is_refused() {
    let dir = scratch("empty");
    let blank = |g: &mut GameRecord| {
        for (_, score) in &mut g.moves {
            *score = NO_SCORE;
        }
    };
    let mut no_validation = games(71, 3, |_| 0);
    blank(&mut no_validation[0]);
    let mut no_training = games(72, 3, |_| 0);
    blank(&mut no_training[1]);
    blank(&mut no_training[2]);
    let a = dataset(&dir.join("a"), 71, &[no_validation]);
    let b = dataset(&dir.join("b"), 72, &[no_training]);
    let (ok_a, text_a, units_a) = convert(&[&a], &dir.join("out-a"), &["--shuffle-seed", "1"]);
    let (ok_b, text_b, units_b) = convert(&[&b], &dir.join("out-b"), &["--shuffle-seed", "1"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!ok_a && units_a.is_empty(), "{text_a}");
    assert!(text_a.contains("no validation position"), "{text_a}");
    assert!(!ok_b && units_b.is_empty(), "{text_b}");
    assert!(text_b.contains("no training position"), "{text_b}");
}

/// Each provenance line of a manifest edited in turn, every hash still matching, is refused naming
/// the field and both values, and a line removed is refused naming it.
#[test]
fn a_manifest_whose_provenance_disagrees_with_the_headers_is_refused() {
    let dir = scratch("provenance");
    let manifest = dataset(&dir.join("data"), 81, &[games(81, 3, |_| 0)]);
    let text = std::fs::read_to_string(&manifest).expect("reads");
    let edits = [
        ("commit", hex(&[2; 20])),
        ("version", "0.0.0-other".to_string()),
        ("nodes", "4000".to_string()),
        ("screen-nodes", "4000".to_string()),
        ("hash", "8".to_string()),
        ("random-plies", "7".to_string()),
        ("window", "150".to_string()),
        ("standard-share", "40".to_string()),
        ("chunk-games", "999".to_string()),
        ("run-seeds", format!("{:016x}", 82)),
    ];
    let mut tried = Vec::new();
    for (field, value) in edits {
        let edited: Vec<String> = text
            .lines()
            .map(|l| {
                if l.split('\t').next() == Some(field) {
                    format!("{field}\t{value}")
                } else {
                    l.to_string()
                }
            })
            .collect();
        let edited = edited.join("\n") + "\n";
        let changed = edited != text;
        std::fs::write(&manifest, edited).expect("writes");
        let out = dir.join(format!("out-{field}"));
        tried.push((
            field,
            changed,
            convert(&[&manifest], &out, &["--shuffle-seed", "1"]),
        ));
    }
    let removed: Vec<&str> = text
        .lines()
        .filter(|l| !l.starts_with("window\t"))
        .collect();
    std::fs::write(&manifest, removed.join("\n") + "\n").expect("writes");
    let (ok_removed, text_removed, _) = convert(
        &[&manifest],
        &dir.join("out-removed"),
        &["--shuffle-seed", "1"],
    );
    let _ = std::fs::remove_dir_all(&dir);
    for (field, changed, (ok, out, units)) in tried {
        assert!(changed, "{field} is not in the manifest");
        assert!(
            !ok && units.is_empty(),
            "{field} edited was accepted: {out}"
        );
        assert!(
            out.contains(&format!(": {field} ")) && out.contains("and the manifest says"),
            "{field}: {out}"
        );
    }
    assert!(
        !ok_removed && text_removed.contains("names no window"),
        "{text_removed}"
    );
}

/// Two positions with the same pieces and side to move and different castling rights share the
/// network's input and not a position key, so only the reading by input counts them.
#[test]
fn the_overlap_by_network_input_is_read_beside_the_key_overlap() {
    let plies = [
        "e2e4", "e7e5", "g1f3", "g8f6", "f3g1", "f6g8", "b1c3", "b8c6",
    ];
    let castles_kept = [
        "c3b1", "c6b8", "g1f3", "g8f6", "f3g1", "f6g8", "g1f3", "g8f6", "f3g1",
    ];
    let castles_lost = [
        "c3b1", "c6b8", "e1e2", "e8e7", "e2e1", "e7e8", "g1f3", "g8f6", "f3g1",
    ];
    let chunk = vec![
        scripted(0, &plies, &castles_kept),
        scripted(1, &plies, &castles_lost),
    ];
    let dir = scratch("input-overlap");
    let manifest = dataset(&dir.join("data"), 91, &[chunk]);
    let (ok, text, _) = convert(&[&manifest], &dir.join("out"), &["--shuffle-seed", "1"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "{text}");
    assert!(
        text.contains("holdout positions whose key is also in training: 0"),
        "{text}"
    );
    assert!(
        text.contains(
            "holdout positions whose network input (768 features and the side to move) is also in \
             training: 1"
        ),
        "{text}"
    );
}

/// The overlap by network input and the repeats within each split are read by start kind: a
/// holdout game repeats one of its positions and shares three with training, while the uniform
/// game shares one of its two.
#[test]
fn the_overlap_and_the_repeats_are_read_by_start_kind() {
    let plies = [
        "e2e4", "e7e5", "g1f3", "g8f6", "f3g1", "f6g8", "b1c3", "b8c6",
    ];
    let shuffle = |a: [&'static str; 4], b: [&'static str; 4]| [a, b].concat();
    let c_knights = ["c3b1", "c6b8", "b1c3", "b8c6"];
    let g_knights = ["g1f3", "g8f6", "f3g1", "f6g8"];
    let a_knights = ["c3a4", "c6a5", "a4c3", "a5c6"];
    let e_knights = ["g1e2", "g8e7", "e2g1", "e7g8"];
    let game = |index: u32, kind: u8, filler: Vec<&str>, kept: &[&str]| {
        let moves: Vec<&str> = filler.iter().chain(kept).copied().collect();
        let mut record = scripted(index, &plies, &moves);
        record.kind = kind;
        record
    };
    let standard = vec![
        game(
            0,
            1,
            shuffle(c_knights, c_knights),
            &["g1f3", "g8f6", "f3g1", "f6g8", "g1f3"],
        ),
        game(1, 1, shuffle(g_knights, g_knights), &["g1f3"]),
        game(2, 1, shuffle(c_knights, g_knights), &["g1f3", "g8f6"]),
        game(3, 1, shuffle(g_knights, c_knights), &["a2a3"]),
    ];
    let uniform = vec![
        game(0, 0, shuffle(a_knights, a_knights), &["h2h3", "h7h6"]),
        game(1, 0, shuffle(e_knights, e_knights), &["d2d3"]),
    ];
    let dir = scratch("overlap-by-kind");
    let manifest = dataset(&dir.join("data"), 93, &[standard, uniform]);
    let (ok, text, _) = convert(&[&manifest], &dir.join("out"), &["--shuffle-seed", "1"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "{text}");
    for line in [
        "standard holdout positions whose network input is also in training: 3 of 5",
        "standard repeats by network input within training 2 of 4, within holdout 1 of 5",
        "uniform holdout positions whose network input is also in training: 1 of 2",
        "uniform repeats by network input within training 0 of 1, within holdout 0 of 2",
    ] {
        assert!(text.contains(line), "no `{line}` in\n{text}");
    }
}

/// With a cap of four, each network input keeps four training copies, met in an order the shuffle
/// seed fixes, and the rest are dropped and counted; validation and an uncapped run keep every
/// copy.
#[test]
fn training_keeps_at_most_the_cap_copies_of_an_input() {
    let plies = [
        "e2e4", "e7e5", "g1f3", "g8f6", "f3g1", "f6g8", "b1c3", "b8c6",
    ];
    let filler = [
        "c3b1", "c6b8", "b1c3", "b8c6", "c3b1", "c6b8", "b1c3", "b8c6",
    ];
    let cycle = ["g1f3", "g8f6", "f3g1", "f6g8"];
    // Three cycles visit four inputs three times each, then a last move apart in each game keeps
    // the games distinct while its position is the cycle's first again.
    let game = |index: u32, last: &str| {
        let moves: Vec<&str> = filler
            .iter()
            .chain(cycle.iter().cycle().take(12))
            .chain(std::iter::once(&last))
            .copied()
            .collect();
        scripted(index, &plies, &moves)
    };
    let chunk = vec![
        game(0, "a2a3"),
        game(1, "b2b3"),
        game(2, "h2h3"),
        game(3, "a2a4"),
    ];
    let dir = scratch("copies-cap");
    let manifest = dataset(&dir.join("data"), 95, &[chunk]);
    let (ok, text, units) = convert(
        &[&manifest],
        &dir.join("capped"),
        &["--shuffle-seed", "1", "--max-copies", "4"],
    );
    assert!(ok, "{text}");
    let (again_ok, again, again_units) = convert(
        &[&manifest],
        &dir.join("capped-again"),
        &["--shuffle-seed", "1", "--max-copies", "4"],
    );
    assert!(again_ok, "{again}");
    let bytes = |unit: &Path, file: &str| std::fs::read(unit.join(file)).expect("reads");
    let same_again = ["train.bin", "holdout.bin", "report.txt", "MANIFEST.tsv"]
        .map(|file| bytes(&units[0], file) == bytes(&again_units[0], file));
    let same_unit = units[0].file_name() == again_units[0].file_name();
    let (train, holdout) = (
        records(&units[0].join("train.bin")).len(),
        records(&units[0].join("holdout.bin")).len(),
    );
    let (whole_ok, whole, whole_units) =
        convert(&[&manifest], &dir.join("whole"), &["--shuffle-seed", "1"]);
    assert!(whole_ok, "{whole}");
    let whole_train = records(&whole_units[0].join("train.bin")).len();
    let manifest_text =
        std::fs::read_to_string(units[0].join("MANIFEST.tsv")).expect("the unit's manifest");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        whole_train, 39,
        "three training games of thirteen positions"
    );
    assert!(
        whole.contains(
            "standard training positions by copies of their network input: 1 0 2-8 0 9-64 39"
        ),
        "{whole}"
    );
    assert_eq!((train, holdout), (16, 13));
    assert_eq!(same_again, [true; 4], "the same seed wrote other bytes");
    assert!(same_unit, "the same seed published another unit");
    for line in [
        "standard training positions past 4 copies of their network input, dropped: 23",
        "standard training positions by copies of their network input: 1 0 2-8 16 9-64 0",
        // The three training games' 21 moves each; the held-out game's are not counted.
        "copy counter sized for 63 training positions",
    ] {
        assert!(text.contains(line), "no `{line}` in\n{text}");
    }
    assert!(
        manifest_text.contains("at most 4 training copies of a network input"),
        "{manifest_text}"
    );
}

/// The report's sample changes the report and nothing else: the same records in the same order, the
/// sampled figures scaled and marked, and the manifest naming the sample.
#[test]
fn a_report_sample_leaves_the_records_as_they_were() {
    let dir = scratch("report-sample");
    let manifest = dataset(
        &dir.join("data"),
        97,
        &[games(97, 40, |i| u8::from(i % 2 == 0))],
    );
    let (whole_ok, whole, whole_units) =
        convert(&[&manifest], &dir.join("whole"), &["--shuffle-seed", "7"]);
    let (ok, text, units) = convert(
        &[&manifest],
        &dir.join("sampled"),
        &["--shuffle-seed", "7", "--report-sample", "4"],
    );
    assert!(whole_ok && ok, "{whole}\n{text}");
    let bytes = |unit: &Path, file: &str| std::fs::read(unit.join(file)).expect("reads");
    let same = ["train.bin", "holdout.bin"]
        .map(|file| bytes(&whole_units[0], file) == bytes(&units[0], file));
    let manifest_text =
        std::fs::read_to_string(units[0].join("MANIFEST.tsv")).expect("the unit's manifest");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(same, [true, true], "the sample changed the records");
    assert!(!whole.contains("keys, scaled"), "{whole}");
    let scaled: Vec<&str> = text
        .lines()
        .filter(|l| l.ends_with("(1 in 4 keys, scaled)"))
        .collect();
    assert_eq!(scaled.len(), 10, "{text}");
    for line in &scaled {
        // The labels' own numbers go first, so only the figures are left to read.
        let mut bare = line
            .replace("(1 in 4 keys, scaled)", "")
            .replace(": 1 ", ": ");
        for label in ["over-512", "65-512", "9-64", "2-8", "768"] {
            bare = bare.replace(label, " ");
        }
        // A game's own repeats are counted whole, and only the figure after them is sampled.
        if let Some(at) = bare.find("within-game ") {
            let end = bare[at..].find(" across").map_or(bare.len(), |e| at + e);
            bare.replace_range(at..end, "");
        }
        let figures: Vec<u64> = bare
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|w| w.parse().ok())
            .collect();
        assert!(!figures.is_empty(), "no figure in `{line}`");
        for figure in figures {
            assert_eq!(figure % 4, 0, "{figure} in `{line}` is not scaled by 4");
        }
    }
    assert!(
        manifest_text.contains("report figures by key and input from 1 key in 4"),
        "{manifest_text}"
    );
}

/// A record's score and its result for the mover, read from the layout.
fn label(record: &[u8]) -> (i16, u8) {
    (i16::from_le_bytes([record[24], record[25]]), record[26])
}

fn all_records(unit: &Path) -> Vec<Vec<u8>> {
    let mut all = records(&unit.join("train.bin"));
    all.extend(records(&unit.join("holdout.bin")));
    all
}

/// Twelve games whose scores give White 30 until ply 19 and 800 from ply 20, so a rule of 750 over
/// 6 plies holds at ply 25 in each; a third of them are White's win by their own result.
fn decided_games() -> Vec<GameRecord> {
    let mut chunk = games(21, 12, |_| 1);
    for record in &mut chunk {
        assert!(record.moves.len() > 30, "a game too short to cut");
        for (ply, m) in record.moves.iter_mut().enumerate() {
            let white = if ply < 20 { 30 } else { 800 };
            m.1 = if ply % 2 == 0 { white } else { -white };
        }
    }
    chunk
}

/// A cut drops every position after the ply the rule holds at and nothing before it, counts the
/// games whose own result the rule did not name, and leaves each kept record its game's result.
#[test]
fn a_game_is_cut_after_its_scores_hold_the_rule_and_keeps_its_result() {
    let dir = scratch("cut");
    let chunk = decided_games();
    let manifest = dataset(&dir.join("data"), 21, std::slice::from_ref(&chunk));
    let (ok, plain, units) = convert(&[&manifest], &dir.join("plain"), &["--shuffle-seed", "5"]);
    assert!(ok, "{plain}");
    let before = all_records(&units[0]);
    let flags = ["--shuffle-seed", "5", "--adjudicate", "750,6,10,12"];
    let (ok, text, units) = convert(&[&manifest], &dir.join("cut"), &flags);
    assert!(ok, "{text}");
    let after = all_records(&units[0]);
    let filters = std::fs::read_to_string(units[0].join("MANIFEST.tsv")).expect("a manifest");
    let _ = std::fs::remove_dir_all(&dir);
    let dropped: usize = chunk.iter().map(|r| r.moves.len() - 26).sum();
    let line = format!(
        "  standard adjudication rule held in games as a win 12 as a draw 0, against the game's \
         result 8; games cut 12, positions after the cut dropped {dropped}\n"
    );
    assert!(text.contains(&line), "{line}\n{text}");
    assert!(!plain.contains("adjudication"), "{plain}");
    let late = |r: &Vec<u8>| label(r).0.unsigned_abs() == 800;
    assert_eq!(
        after.len(),
        before.iter().filter(|r| !late(r)).count() + after.iter().filter(|r| late(r)).count()
    );
    assert!(after.iter().filter(|r| late(r)).count() < before.iter().filter(|r| late(r)).count());
    assert!(
        after.iter().any(|r| label(r) == (30, LOSS)),
        "no record kept the result of a game the rule called for White and Black won"
    );
    assert!(
        filters
            .contains("100% of games cut after 750 cp over 6 plies or under 10 cp over 12 plies"),
        "{filters}"
    );
}

/// The share of games cut is drawn from the shuffle seed: the same seed cuts the same games, and a
/// share of half cuts some and not all.
#[test]
fn the_share_of_games_cut_is_drawn_from_the_shuffle_seed() {
    let dir = scratch("cut-share");
    let manifest = dataset(&dir.join("data"), 22, &[decided_games()]);
    let flags = [
        "--shuffle-seed",
        "5",
        "--adjudicate",
        "750,6,10,12",
        "--adjudicate-share",
        "50",
    ];
    let (ok, first, a) = convert(&[&manifest], &dir.join("a"), &flags);
    assert!(ok, "{first}");
    let (ok, second, b) = convert(&[&manifest], &dir.join("b"), &flags);
    assert!(ok, "{second}");
    let same = std::fs::read(a[0].join("train.bin")).expect("reads")
        == std::fs::read(b[0].join("train.bin")).expect("reads");
    let (refused, why, _) = convert(
        &[&manifest],
        &dir.join("c"),
        &["--shuffle-seed", "5", "--adjudicate-share", "50"],
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert!(same, "one seed cut different games");
    assert!(
        !refused && why.contains("--adjudicate-share needs --adjudicate"),
        "{why}"
    );
    let cut: u32 = first
        .split("standard adjudication")
        .nth(1)
        .expect("the standard games' row")
        .split("games cut ")
        .nth(1)
        .and_then(|rest| rest.split(',').next())
        .and_then(|n| n.parse().ok())
        .expect("the count of games cut");
    assert!((1..12).contains(&cut), "half of twelve games cut {cut}");
}

/// A piece count the table keeps none of leaves no record, the rest are untouched in number, and
/// the manifest names the table by its SHA-256.
#[test]
fn a_piece_count_is_thinned_to_its_table_and_the_table_is_named() {
    let dir = scratch("thin");
    let manifest = dataset(&dir.join("data"), 23, &[games(23, 20, |_| 0)]);
    let table = dir.join("keep.txt");
    std::fs::write(&table, "# pieces percent\n32 0\n").expect("writes");
    let digest = hex(&sha256(&std::fs::read(&table).expect("reads")));
    let flags = [
        "--shuffle-seed",
        "5",
        "--piece-keep",
        table.to_str().expect("a path"),
    ];
    let (ok, text, units) = convert(&[&manifest], &dir.join("out"), &flags);
    assert!(ok, "{text}");
    let filters = std::fs::read_to_string(units[0].join("MANIFEST.tsv")).expect("a manifest");
    let (ok, plain, _) = convert(&[&manifest], &dir.join("plain"), &["--shuffle-seed", "5"]);
    assert!(ok, "{plain}");
    std::fs::write(&table, "40 50\n").expect("writes");
    let (refused, why, _) = convert(&[&manifest], &dir.join("bad"), &flags);
    let _ = std::fs::remove_dir_all(&dir);
    let full = |report: &str| -> String {
        let row = report
            .lines()
            .find(|l| l.contains("uniform kept by pieces from 2 to 32"))
            .expect("the row by piece count");
        row.rsplit("; ").next().expect("the last count").to_string()
    };
    assert_eq!(full(&text), "0 0 0", "{text}");
    assert_ne!(
        full(&plain),
        "0 0 0",
        "the games never held 32 pieces in the window"
    );
    assert!(
        !text.contains("uniform thinned by piece count 0\n"),
        "{text}"
    );
    assert!(
        filters.contains(&format!("kept by piece count from the table {digest}")),
        "{filters}"
    );
    assert!(
        !refused && why.contains("is not a piece count from 2 to 32"),
        "{why}"
    );
}

/// At a slope of 1 a score of 40 or more is a certain win or loss, so a record whose result says
/// the opposite is always skipped and one that agrees never is.
#[test]
fn a_position_whose_score_contradicts_its_result_is_skipped() {
    let dir = scratch("skip");
    let manifest = dataset(&dir.join("data"), 24, &[games(24, 30, |_| 0)]);
    let (ok, plain, units) = convert(&[&manifest], &dir.join("plain"), &["--shuffle-seed", "5"]);
    assert!(ok, "{plain}");
    let before = all_records(&units[0]);
    let flags = ["--shuffle-seed", "5", "--contradiction-skip", "1"];
    let (ok, text, units) = convert(&[&manifest], &dir.join("out"), &flags);
    assert!(ok, "{text}");
    let after = all_records(&units[0]);
    let _ = std::fs::remove_dir_all(&dir);
    let clear = |r: &&Vec<u8>| label(r).0.unsigned_abs() >= 40 && label(r).1 != DRAW;
    let agrees = |r: &&Vec<u8>| (label(r).0 > 0) == (label(r).1 == WIN);
    assert!(
        before.iter().filter(clear).any(|r| !agrees(&r)),
        "no contradiction was planted"
    );
    assert!(
        after.iter().filter(clear).all(|r| agrees(&r)),
        "a contradicted record was kept"
    );
    assert_eq!(
        after.iter().filter(clear).count(),
        before.iter().filter(clear).filter(agrees).count(),
        "a record whose labels agree was skipped"
    );
    let skipped = before.len() - after.len();
    assert!(
        text.contains(&format!("uniform contradiction-skipped {skipped}\n")),
        "{text}"
    );
}

/// A mate score is dropped without the flag and kept at the ceiling with it, its sign its own.
#[test]
fn a_mate_score_is_kept_at_the_ceiling_it_is_given() {
    let dir = scratch("mates");
    let manifest = dataset(&dir.join("data"), 25, &[games(25, 30, |_| 0)]);
    let (ok, plain, units) = convert(&[&manifest], &dir.join("plain"), &["--shuffle-seed", "5"]);
    assert!(ok, "{plain}");
    let before = all_records(&units[0]);
    let flags = ["--shuffle-seed", "5", "--mate-score", "2000"];
    let (ok, text, units) = convert(&[&manifest], &dir.join("out"), &flags);
    assert!(ok, "{text}");
    let after = all_records(&units[0]);
    let _ = std::fs::remove_dir_all(&dir);
    let mates = after.iter().filter(|r| label(r).0 == 2000).count();
    assert!(mates > 0, "no planted mate reached the window");
    assert_eq!(after.len(), before.len() + mates);
    assert!(before.iter().all(|r| label(r).0.unsigned_abs() < 2000));
    assert!(
        text.contains(&format!("uniform mates kept {mates}\n")),
        "{text}"
    );
    assert!(text.contains(" mate 0 "), "{text}");
}

/// A handcrafted values file for each chunk in `dir`, as `values_of` writes one.
fn values_for(dir: &Path, run_seed: u64, chunks: &[Vec<GameRecord>], value: fn(i16) -> i16) {
    values_of(dir, run_seed, chunks, HANDCRAFTED, value);
}

/// A values file of `what` for each chunk in `dir`, named as `datagen values` names them, each
/// move's value what `value` gives its stored score.
fn values_of(
    dir: &Path,
    run_seed: u64,
    chunks: &[Vec<GameRecord>],
    what: u8,
    value: fn(i16) -> i16,
) {
    std::fs::create_dir_all(dir).expect("a values directory");
    for (i, records) in chunks.iter().enumerate() {
        let index = u32::try_from(i).expect("an index");
        let bytes = Chunk::bytes(&header(run_seed, index), records).expect("a chunk");
        let games = records
            .iter()
            .map(|r| r.moves.iter().map(|&(_, score)| value(score)).collect())
            .collect();
        let values = Values {
            what,
            chunk: sha256(&bytes),
            games,
        };
        let name = values_name(&chunk_name(run_seed, index));
        std::fs::write(dir.join(name), values.bytes().expect("encoded")).expect("writes");
    }
}

/// A value that agrees with a score below zero and is lost beyond doubt against any other, so a
/// record's disagreement is none where its score is negative and half a win chance or more
/// elsewhere.
fn apart_from_zero_up(score: i16) -> i16 {
    if score < 0 { score } else { -16_000 }
}

fn sorted(mut records: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    records.sort();
    records
}

/// Values alone leave every record as it was and add the disagreement's row to the report and its
/// source to the manifest; values that agree everywhere put every percentile at zero.
#[test]
fn values_alone_change_no_record_and_report_the_disagreement() {
    let dir = scratch("values");
    let chunks = [games(31, 30, |_| 0)];
    let manifest = dataset(&dir.join("data"), 31, &chunks);
    let held = dir.join("held");
    values_for(&held, 31, &chunks, |score| score);
    let (ok, plain, before) = convert(&[&manifest], &dir.join("plain"), &["--shuffle-seed", "5"]);
    assert!(ok, "{plain}");
    let flags = [
        "--shuffle-seed",
        "5",
        "--values",
        held.to_str().expect("a path"),
    ];
    let (ok, text, after) = convert(&[&manifest], &dir.join("out"), &flags);
    assert!(ok, "{text}");
    let same_unit = before[0].file_name() == after[0].file_name();
    let count = all_records(&after[0]).len();
    let filters = std::fs::read_to_string(after[0].join("MANIFEST.tsv")).expect("a manifest");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(same_unit, "values alone changed the records");
    let row = format!(": 50% 0 75% 0 90% 0 95% 0 99% 0 of {count} records\n");
    assert!(text.contains("disagreement of the kept records"), "{text}");
    assert!(text.contains(&row), "{row}\n{text}");
    assert!(!plain.contains("disagreement"), "{plain}");
    assert!(
        filters.contains("disagreement read at a slope of 400 against the values "),
        "{filters}"
    );
    assert!(filters.contains(" scaled by 1000 per mille"), "{filters}");
}

/// With a floor of none, every position that agrees with its value is dropped and every one half a
/// win chance apart is kept; with a floor of all, nothing is dropped.
#[test]
fn positions_that_agree_with_their_value_are_thinned_to_the_floor() {
    let dir = scratch("agree");
    let chunks = [games(32, 30, |_| 0)];
    let manifest = dataset(&dir.join("data"), 32, &chunks);
    let held = dir.join("held");
    values_for(&held, 32, &chunks, apart_from_zero_up);
    let held = held.to_str().expect("a path");
    let (ok, plain, units) = convert(&[&manifest], &dir.join("plain"), &["--shuffle-seed", "5"]);
    assert!(ok, "{plain}");
    let before = all_records(&units[0]);
    let none = [
        "--shuffle-seed",
        "5",
        "--values",
        held,
        "--disagreement-keep",
        "0,500",
    ];
    let (ok, text, units) = convert(&[&manifest], &dir.join("none"), &none);
    assert!(ok, "{text}");
    let after = all_records(&units[0]);
    let filters = std::fs::read_to_string(units[0].join("MANIFEST.tsv")).expect("a manifest");
    let all = [
        "--shuffle-seed",
        "5",
        "--values",
        held,
        "--disagreement-keep",
        "100,500",
    ];
    let (ok, whole, units) = convert(&[&manifest], &dir.join("all"), &all);
    assert!(ok, "{whole}");
    let untouched = all_records(&units[0]);
    let _ = std::fs::remove_dir_all(&dir);
    let agreeing = before.iter().filter(|r| label(r).0 < 0).count();
    assert!(agreeing > 0 && agreeing < before.len(), "{agreeing}");
    let apart: Vec<Vec<u8>> = before.iter().filter(|r| label(r).0 >= 0).cloned().collect();
    assert_eq!(sorted(after), sorted(apart));
    assert!(
        text.contains(&format!("uniform dropped as agreeing {agreeing}\n")),
        "{text}"
    );
    assert!(
        filters.contains("kept by disagreement from 0% to all at 500 thousandths"),
        "{filters}"
    );
    assert_eq!(sorted(untouched), sorted(before));
    assert!(whole.contains("uniform dropped as agreeing 0\n"), "{whole}");
}

/// A training position at the bar or past it is written twice and the holdout is left as it was;
/// under a cap of one copy the second is refused, so the records are the capped conversion's.
#[test]
fn a_position_far_from_its_value_trains_twice_within_the_cap() {
    let dir = scratch("second-copy");
    let chunks = [games(33, 30, |_| 0)];
    let manifest = dataset(&dir.join("data"), 33, &chunks);
    let held = dir.join("held");
    values_for(&held, 33, &chunks, apart_from_zero_up);
    let held = held.to_str().expect("a path");
    let (ok, plain, units) = convert(&[&manifest], &dir.join("plain"), &["--shuffle-seed", "5"]);
    assert!(ok, "{plain}");
    let train = records(&units[0].join("train.bin"));
    let holdout = records(&units[0].join("holdout.bin"));
    let copy = [
        "--shuffle-seed",
        "5",
        "--values",
        held,
        "--disagreement-copy",
        "500",
    ];
    let (ok, text, units) = convert(&[&manifest], &dir.join("copy"), &copy);
    assert!(ok, "{text}");
    let doubled = records(&units[0].join("train.bin"));
    let held_out = records(&units[0].join("holdout.bin"));
    let filters = std::fs::read_to_string(units[0].join("MANIFEST.tsv")).expect("a manifest");
    let capped = ["--shuffle-seed", "5", "--max-copies", "1"];
    let (ok, one, units) = convert(&[&manifest], &dir.join("capped"), &capped);
    assert!(ok, "{one}");
    let single = records(&units[0].join("train.bin"));
    let both = [
        "--shuffle-seed",
        "5",
        "--max-copies",
        "1",
        "--values",
        held,
        "--disagreement-copy",
        "500",
    ];
    let (ok, two, units) = convert(&[&manifest], &dir.join("both"), &both);
    assert!(ok, "{two}");
    let refused = records(&units[0].join("train.bin"));
    let _ = std::fs::remove_dir_all(&dir);
    let far: Vec<Vec<u8>> = train.iter().filter(|r| label(r).0 >= 0).cloned().collect();
    assert!(!far.is_empty() && far.len() < train.len(), "{}", far.len());
    assert!(
        text.contains(&format!("uniform second copies {}\n", far.len())),
        "{text}"
    );
    let mut expected = train.clone();
    expected.extend(far);
    assert_eq!(sorted(doubled), sorted(expected));
    assert_eq!(
        sorted(held_out),
        sorted(holdout),
        "the holdout took a second copy"
    );
    assert!(
        filters.contains("a second training copy at 500 thousandths of disagreement or more"),
        "{filters}"
    );
    assert_eq!(refused, single, "a second copy passed a cap of one");
    assert!(two.contains("uniform second copies 0\n"), "{two}");
}

/// A values file that is missing, of another kind, made from another chunk or a move short is
/// refused by name, and nothing is published.
#[test]
fn a_values_file_that_is_not_its_chunks_is_refused() {
    let dir = scratch("values-refused");
    let chunks = [games(34, 12, |_| 0)];
    let manifest = dataset(&dir.join("data"), 34, &chunks);
    let name = values_name(&chunk_name(34, 0));
    let bytes = Chunk::bytes(&header(34, 0), &chunks[0]).expect("a chunk");
    let good = Values {
        what: HANDCRAFTED,
        chunk: sha256(&bytes),
        games: chunks[0].iter().map(|r| vec![0; r.moves.len()]).collect(),
    };
    let mut short = good.clone();
    short.games[3].pop();
    let mut fewer = good.clone();
    fewer.games.pop();
    let cases = [
        (None, ".cdv: "),
        (
            Some(Values {
                what: 1,
                ..good.clone()
            }),
            "not the handcrafted evaluation",
        ),
        (
            Some(Values {
                chunk: [9; 32],
                ..good.clone()
            }),
            "made from a chunk of SHA-256",
        ),
        (Some(short), " values for "),
        (Some(fewer), " games, and "),
    ];
    let mut outcomes = Vec::new();
    for (i, (values, why)) in cases.iter().enumerate() {
        let held = dir.join(format!("held-{i}"));
        std::fs::create_dir_all(&held).expect("a values directory");
        if let Some(values) = values {
            std::fs::write(held.join(&name), values.bytes().expect("encoded")).expect("writes");
        }
        let flags = [
            "--shuffle-seed",
            "5",
            "--values",
            held.to_str().expect("a path"),
        ];
        let (ok, text, units) = convert(&[&manifest], &dir.join(format!("out-{i}")), &flags);
        outcomes.push((ok, text, units.len(), *why));
    }
    let _ = std::fs::remove_dir_all(&dir);
    for (ok, text, units, why) in outcomes {
        assert!(!ok && text.contains(why), "{why}: {text}");
        assert_eq!(units, 0, "{why}: a unit was published");
    }
}

/// A proof for each kind of stored score: a mate a win, an exact zero a draw, a score under -200 a
/// loss, a position with no score a win it cannot take, and every other unproven.
fn proof_of(score: i16) -> i16 {
    match score {
        0 => 0,
        s if s == NO_SCORE || s >= MATE_BOUND => 1,
        s if s < -200 => -1,
        _ => UNPROVEN,
    }
}

/// The records whose scores `proof_of` leaves unproven, sorted.
fn unproven(records: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let kept = records
        .iter()
        .filter(|r| matches!(label(r).0, -200..=-1 | 1..=299));
    sorted(kept.cloned().collect())
}

/// How many of `records` hold a score `wanted` takes.
fn scored(records: &[Vec<u8>], wanted: impl Fn(i16) -> bool) -> usize {
    records.iter().filter(|r| wanted(label(r).0)).count()
}

/// A proven result replaces both labels of a scored position, a win's score held at the ceiling
/// given, and keeps a mate the base filter drops; an unproven or unscored position is as it was.
#[test]
fn a_proven_result_is_the_target_of_the_position_it_settles() {
    let dir = scratch("proven");
    let chunks = [games(35, 30, |_| 0)];
    let manifest = dataset(&dir.join("data"), 35, &chunks);
    let held = dir.join("held");
    values_of(&held, 35, &chunks, PROVEN, proof_of);
    let (ok, plain, units) = convert(&[&manifest], &dir.join("plain"), &["--shuffle-seed", "5"]);
    assert!(ok, "{plain}");
    let before = all_records(&units[0]);
    let flags = [
        "--shuffle-seed",
        "5",
        "--proven",
        held.to_str().expect("a path"),
        "--proven-score",
        "1500",
    ];
    let (ok, text, units) = convert(&[&manifest], &dir.join("out"), &flags);
    assert!(ok, "{text}");
    let after = all_records(&units[0]);
    let filters = std::fs::read_to_string(units[0].join("MANIFEST.tsv")).expect("a manifest");
    let _ = std::fs::remove_dir_all(&dir);
    let wins = scored(&after, |s| s == 1_500);
    let losses = scored(&after, |s| s == -1_500);
    let draws = scored(&after, |s| s == 0);
    assert!(
        wins > 0 && losses > 0 && draws > 0,
        "{wins} {losses} {draws}"
    );
    assert_eq!(after.len(), before.len() + wins, "the mates kept");
    assert_eq!(losses, scored(&before, |s| s < -200));
    assert_eq!(draws, scored(&before, |s| s == 0));
    for record in &after {
        let (score, result) = label(record);
        match score {
            1_500 => assert_eq!(result, WIN),
            -1_500 => assert_eq!(result, LOSS),
            0 => assert_eq!(result, DRAW),
            _ => {}
        }
    }
    assert_eq!(unproven(&after), unproven(&before));
    let row = format!("labelled by the tables: wins {wins} draws {draws} losses {losses}, ");
    assert!(text.contains(&row), "{row}\n{text}");
    assert!(
        text.contains(&format!(", mates among them {wins}\n")),
        "{text}"
    );
    assert!(!plain.contains("labelled by the tables"), "{plain}");
    assert!(filters.contains("proven results "), "{filters}");
    assert!(filters.contains(" a win's score 1500"), "{filters}");
}

/// A proven result that names no outcome, or a file of the other kind under either flag, is
/// refused by name, and nothing is published.
#[test]
fn a_proof_that_is_not_one_is_refused() {
    let dir = scratch("proven-refused");
    let chunks = [games(36, 12, |_| 0)];
    let manifest = dataset(&dir.join("data"), 36, &chunks);
    let odd = dir.join("odd");
    values_of(&odd, 36, &chunks, PROVEN, |_| 7);
    let handcrafted = dir.join("handcrafted");
    values_of(&handcrafted, 36, &chunks, HANDCRAFTED, |_| 0);
    let proven = dir.join("proven");
    values_of(&proven, 36, &chunks, PROVEN, |_| 0);
    let cases = [
        ("--proven", odd, "7 is not a proven result"),
        ("--proven", handcrafted, "not the tables' proven"),
        ("--values", proven, "not the handcrafted"),
    ];
    let mut outcomes = Vec::new();
    for (i, (flag, held, why)) in cases.iter().enumerate() {
        let held = held.to_str().expect("a path");
        let mut flags = vec!["--shuffle-seed", "5", *flag, held];
        if *flag == "--proven" {
            flags.extend(["--proven-score", "1500"]);
        }
        let (ok, text, units) = convert(&[&manifest], &dir.join(format!("out-{i}")), &flags);
        outcomes.push((ok, text, units.len(), *why));
    }
    let _ = std::fs::remove_dir_all(&dir);
    for (ok, text, units, why) in outcomes {
        assert!(!ok && text.contains(why), "{why}: {text}");
        assert_eq!(units, 0, "{why}: a unit was published");
    }
}

/// A re-searched score for each kind of stored score: a decided win above 250, a decided loss under
/// -250, a score 1,000 higher from 100 to 200, and every other unsearched.
fn research_of(score: i16) -> i16 {
    match score {
        251..=299 => DECIDED_WIN,
        -300..=-251 => DECIDED_LOSS,
        100..=200 => score + 1_000,
        _ => UNSEARCHED,
    }
}

/// The records whose scores `research_of` leaves alone, sorted.
fn unsearched(records: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let kept = records
        .iter()
        .filter(|r| matches!(label(r).0, -250..=99 | 201..=250));
    sorted(kept.cloned().collect())
}

/// A re-searched score labels its position with the game's own result; a decided one is a proven
/// result with a score given for it and dropped as decided without one; every other position is as
/// it was.
#[test]
fn a_re_searched_score_labels_the_position_it_holds() {
    let dir = scratch("researched");
    let chunks = [games(39, 30, |_| 0)];
    let manifest = dataset(&dir.join("data"), 39, &chunks);
    let held = dir.join("held");
    values_of(&held, 39, &chunks, RESEARCHED, research_of);
    let (ok, plain, units) = convert(&[&manifest], &dir.join("plain"), &["--shuffle-seed", "5"]);
    assert!(ok, "{plain}");
    let before = all_records(&units[0]);
    let path = held.to_str().expect("a path");
    let mut outcomes = Vec::new();
    for (out, scored_too) in [("with", true), ("without", false)] {
        let mut flags = vec!["--shuffle-seed", "5", "--researched", path];
        if scored_too {
            flags.extend(["--proven-score", "1500"]);
        }
        let (ok, text, units) = convert(&[&manifest], &dir.join(out), &flags);
        assert!(ok, "{text}");
        let written = std::fs::read_to_string(units[0].join("MANIFEST.tsv")).expect("a manifest");
        outcomes.push((text, written, all_records(&units[0])));
    }
    let _ = std::fs::remove_dir_all(&dir);
    let wins = scored(&before, |s| (251..=299).contains(&s));
    let losses = scored(&before, |s| (-300..=-251).contains(&s));
    let moved = scored(&before, |s| (100..=200).contains(&s));
    assert!(
        wins > 0 && losses > 0 && moved > 0,
        "{wins} {losses} {moved}"
    );
    let (text, written, with) = &outcomes[0];
    assert_eq!(with.len(), before.len());
    assert_eq!(scored(with, |s| s == 1_500), wins);
    assert_eq!(scored(with, |s| s == -1_500), losses);
    assert_eq!(scored(with, |s| (1_100..=1_200).contains(&s)), moved);
    for record in with {
        match label(record).0 {
            1_500 => assert_eq!(label(record).1, WIN),
            -1_500 => assert_eq!(label(record).1, LOSS),
            _ => {}
        }
    }
    assert_eq!(unsearched(with), unsearched(&before));
    let (decided, labelled) = (wins + losses, moved + wins + losses);
    let row = format!("labelled by a re-searched score {labelled}, ");
    assert!(text.contains(&row), "{row}\n{text}");
    let row = format!("kept as a proven result from one {decided}\n");
    assert!(text.contains(&row), "{row}\n{text}");
    assert!(written.contains("the re-searched scores "), "{written}");
    assert!(
        written.contains("a decided one a proven result at 1500"),
        "{written}"
    );
    let (_, _, without) = &outcomes[1];
    assert_eq!(without.len(), before.len() - decided);
    assert_eq!(scored(without, |s| (1_100..=1_200).contains(&s)), moved);
}

/// A re-searched score past the mate bound that marks no decided side is refused by name.
#[test]
fn a_re_searched_score_past_the_mate_bound_is_refused() {
    let dir = scratch("researched-refused");
    let chunks = [games(40, 12, |_| 0)];
    let manifest = dataset(&dir.join("data"), 40, &chunks);
    let held = dir.join("held");
    values_of(&held, 40, &chunks, RESEARCHED, |_| 31_800);
    let path = held.to_str().expect("a path");
    let flags = ["--shuffle-seed", "5", "--researched", path];
    let (ok, text, units) = convert(&[&manifest], &dir.join("out"), &flags);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        !ok && text.contains("31800 is not a re-searched score"),
        "{text}"
    );
    assert_eq!(units.len(), 0);
}

/// The binpack format note's worked example, the start then e2 to e4 scored 30 in a game White won
/// and e7 to e5 scored -25, its ply set to 20 so both positions fall inside the window.
const EXAMPLE_BINPACK: [u8; 44] = [
    0x42, 0x49, 0x4E, 0x50, 0x24, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF,
    0x2D, 0x84, 0x4A, 0xD2, 0x00, 0x00, 0x00, 0x00, 0x11, 0x11, 0x11, 0x11, 0x3E, 0x95, 0x5B, 0xE3,
    0x0C, 0x70, 0x00, 0x3C, 0x80, 0x14, 0x00, 0x00, 0x00, 0x01, 0x42, 0x80,
];

/// A binpack's positions join the games' in one unit, each labelled by its value and result, as
/// many as the count asks and the first of them first; the report and manifest name the file.
#[test]
fn binpack_positions_are_kept_beside_the_games() {
    let dir = scratch("binpack");
    let manifest = dataset(&dir.join("data"), 37, &[games(37, 12, |_| 0)]);
    let packed = dir.join("example.binpack");
    std::fs::write(&packed, EXAMPLE_BINPACK).expect("writes");
    let file = packed.to_str().expect("a path");
    let (ok, plain, units) = convert(&[&manifest], &dir.join("plain"), &["--shuffle-seed", "5"]);
    assert!(ok, "{plain}");
    let before = all_records(&units[0]);
    let mut outcomes = Vec::new();
    for take in ["2", "1"] {
        let flags = [
            "--shuffle-seed",
            "5",
            "--binpack",
            file,
            "--binpack-take",
            take,
        ];
        let (ok, text, units) = convert(&[&manifest], &dir.join(format!("out-{take}")), &flags);
        assert!(ok, "{text}");
        let written = std::fs::read_to_string(units[0].join("MANIFEST.tsv")).expect("a manifest");
        outcomes.push((text, written, all_records(&units[0])));
    }
    let _ = std::fs::remove_dir_all(&dir);
    let start = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 11";
    let after = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 11";
    let record = |fen: &str, score: i16, result: u8| {
        encode(&Board::from_fen(fen).expect("a position"), score, result).to_vec()
    };
    let added = [record(start, 1, WIN), record(after, -1, LOSS)];
    for ((text, written, records), n) in outcomes.into_iter().zip([2, 1]) {
        let mut expected = before.clone();
        expected.extend_from_slice(&added[..n]);
        assert_eq!(sorted(records), sorted(expected), "{n}");
        let line = "chains 1 positions 2";
        assert!(text.contains("binpack ") && text.contains(line), "{text}");
        assert!(
            text.contains("leaning to a decided result 2 and against it 0, past the full scale 0"),
            "{text}"
        );
        assert!(
            text.contains("opposite sign or zero 1 and of the same sign 0; positions holding"),
            "{text}"
        );
        assert!(written.contains("\nbinpack\t"), "{written}");
        assert!(written.contains("\nkept\tbinpack\tstandard\t"), "{written}");
        assert!(
            written.contains(", binpack positions kept up to "),
            "{written}"
        );
    }
}

/// A binpack cut short at its end is read to its last whole block, and the bytes left are counted.
#[test]
fn a_binpack_cut_inside_a_block_is_read_to_its_last_whole_one() {
    let dir = scratch("binpack-cut");
    let manifest = dataset(&dir.join("data"), 38, &[games(38, 12, |_| 0)]);
    let packed = dir.join("cut.binpack");
    let mut bytes = EXAMPLE_BINPACK.to_vec();
    bytes.extend_from_slice(&EXAMPLE_BINPACK[..20]);
    std::fs::write(&packed, bytes).expect("writes");
    let file = packed.to_str().expect("a path");
    let flags = [
        "--shuffle-seed",
        "5",
        "--binpack",
        file,
        "--binpack-take",
        "9",
    ];
    let (ok, text, _) = convert(&[&manifest], &dir.join("out"), &flags);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "{text}");
    assert!(
        text.contains(" bytes 44 cut-block-bytes-unread 20 "),
        "{text}"
    );
}

/// A stem of `fen`'s position, no rook coded as holding a right, its move e2 to e3, a score of 100
/// at ply 20 in a drawn game, and no movetext.
fn stem960(fen: &str) -> Vec<u8> {
    let board = Board::from_fen(fen).expect("a start");
    let (mut occupied, mut nibbles, mut i) = (0_u64, [0_u8; 16], 0);
    for sq in 0..64_u8 {
        let Some(piece) = board.piece_at(Square::new(sq)) else {
            continue;
        };
        occupied |= 1 << sq;
        let plain = "PpNnBbRrQqKk"
            .find(piece.to_char())
            .expect("a piece letter");
        let code = u8::try_from(plain).expect("under 12");
        nibbles[i / 2] |= if i % 2 == 0 { code } else { code << 4 };
        i += 1;
    }
    let mut bytes = occupied.to_be_bytes().to_vec();
    bytes.extend(nibbles);
    bytes.extend([0x0C, 0x50, 0x00, 0xC8, 0x00, 0x14, 0x00, 0x00, 0x00, 0x00]);
    bytes
}

/// Chess960 binpack positions stand in for the games as a unit's Chess960 half, counted with the
/// Chess960 starts, and a standard binpack matched to them is read after them.
#[test]
fn chess960_binpack_positions_stand_in_for_the_games_beside_a_matched_binpack() {
    let dir = scratch("binpack960");
    let stems: Vec<u8> = (0..24).flat_map(|n| stem960(&dfrc_fen(n, n))).collect();
    let mut bytes = b"BINP".to_vec();
    bytes.extend(u32::try_from(stems.len()).expect("small").to_le_bytes());
    bytes.extend(stems);
    let chess960 = dir.join("starts.c960.binpack");
    std::fs::write(&chess960, bytes).expect("writes");
    let standard = dir.join("example.binpack");
    std::fs::write(&standard, EXAMPLE_BINPACK).expect("writes");
    let flags = [
        "--shuffle-seed",
        "5",
        "--every",
        "2",
        "--binpack960",
        chess960.to_str().expect("a path"),
        "--binpack960-take",
        "20",
        "--binpack960-scale",
        "plain",
        "--binpack",
        standard.to_str().expect("a path"),
        "--binpack-take",
        "matched",
    ];
    let (ok, text, units) = convert(&[], &dir.join("out"), &flags);
    assert!(ok, "{text}");
    let written = std::fs::read_to_string(units[0].join("MANIFEST.tsv")).expect("a manifest");
    let _ = std::fs::remove_dir_all(&dir);
    let kept = |kind: &str| -> u64 {
        let row = format!("kept\tbinpack\t{kind}\t");
        let line = written
            .lines()
            .find(|l| l.starts_with(&row))
            .expect("a kept row");
        line.split('\t')
            .skip(3)
            .map(|n| n.parse::<u64>().expect("a count"))
            .sum()
    };
    assert_eq!(kept("uniform"), 20, "{written}");
    assert_eq!(kept("standard"), 2, "{written}");
    assert!(written.contains("\nbinpack960\t"), "{written}");
    assert!(
        written.contains("undone to the expected-score difference Q"),
        "{written}"
    );
    assert!(
        text.contains("chains 24 positions 24, stopped once the count was kept"),
        "{text}"
    );
}

/// A conversion read on one thread and on several writes the same bytes and the same report, with
/// every filter whose choices depend on the order of the games turned on.
#[test]
fn the_records_and_the_report_are_the_same_at_any_thread_count() {
    let dir = scratch("threads");
    let manifest = dataset(
        &dir.join("data"),
        9,
        &[
            games(11, 300, |i| u8::from(i % 2 == 0)),
            games(12, 300, |i| u8::from(i % 5 == 0)),
        ],
    );
    let flags = [
        "--shuffle-seed",
        "3",
        "--dedup",
        "--max-copies",
        "2",
        "--swing-cap",
        "250",
        "--adjudicate",
        "200,6,20,10",
        "--adjudicate-share",
        "50",
        "--contradiction-skip",
        "300",
    ];
    let unit = |name: &str, threads: &str| {
        let out = dir.join(name);
        let mut extra = flags.to_vec();
        extra.extend(["--threads", threads]);
        let (ok, text, units) = convert(&[&manifest], &out, &extra);
        assert!(ok, "{text}");
        let unit = units[0].clone();
        let read = |file: &str| std::fs::read(unit.join(file)).expect("reads");
        (
            unit.file_name().map(std::ffi::OsStr::to_os_string),
            read("train.bin"),
            read("holdout.bin"),
            read("report.txt"),
            read("MANIFEST.tsv"),
        )
    };
    let one = unit("one", "1");
    let seven = unit("seven", "7");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!one.1.is_empty() && !one.2.is_empty(), "nothing was kept");
    assert_eq!(one.0, seven.0, "the unit's name differs");
    assert!(one.1 == seven.1, "train.bin differs");
    assert!(one.2 == seven.2, "holdout.bin differs");
    assert_eq!(
        String::from_utf8_lossy(&one.3),
        String::from_utf8_lossy(&seven.3)
    );
    assert_eq!(
        String::from_utf8_lossy(&one.4),
        String::from_utf8_lossy(&seven.4)
    );
}

/// The cap decided in shards of network inputs, each in a pass of its own, writes the same bytes
/// and the same report as one table, and sharding is refused where it cannot be the same.
#[test]
fn the_cap_decided_in_shards_writes_what_one_table_writes() {
    let dir = scratch("shards");
    let manifest = dataset(
        &dir.join("data"),
        13,
        &[
            games(21, 300, |i| u8::from(i % 2 == 0)),
            games(22, 300, |i| u8::from(i % 3 == 0)),
        ],
    );
    let unit = |name: &str, shards: &str| {
        let out = dir.join(name);
        let flags = [
            "--shuffle-seed",
            "5",
            "--max-copies",
            "1",
            "--threads",
            "3",
            "--copy-shards",
            shards,
        ];
        let (ok, text, units) = convert(&[&manifest], &out, &flags);
        assert!(ok, "{text}");
        let unit = units[0].clone();
        let read = |file: &str| std::fs::read(unit.join(file)).expect("reads");
        (read("train.bin"), read("holdout.bin"), read("report.txt"))
    };
    let one = unit("one", "1");
    let five = unit("five", "5");
    let refused = [
        vec!["--shuffle-seed", "5", "--copy-shards", "2"],
        vec![
            "--shuffle-seed",
            "5",
            "--max-copies",
            "1",
            "--dedup",
            "--copy-shards",
            "2",
        ],
    ]
    .map(|flags| convert(&[&manifest], &dir.join("refused"), &flags));
    let _ = std::fs::remove_dir_all(&dir);
    let report = String::from_utf8_lossy(&one.2).to_string();
    assert!(report.contains("past 1 copies"), "{report}");
    assert!(one.0 == five.0, "train.bin differs");
    assert!(one.1 == five.1, "holdout.bin differs");
    assert_eq!(report, String::from_utf8_lossy(&five.2));
    for (ok, text, units) in refused {
        assert!(!ok && units.is_empty(), "{text}");
        assert!(text.contains("--copy-shards needs --max-copies"), "{text}");
    }
}
