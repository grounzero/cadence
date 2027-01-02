// SPDX-License-Identifier: GPL-3.0-or-later

//! The trainer's own outputs need a GPU, so these tests cover what surrounds them: how a holdout
//! record is read back, how the loss is worked out, and which holdout a manifest allows.

mod common;

use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;

use bulletformat::ChessBoard;
use cadence_core::chess960::dfrc_fen;
use cadence_core::position::Board;
use cadence_core::random::Rng;
use cadence_core::{FenStyle, START_FEN, generate_legal};
use cadence_dataset::trainer::encode;
use cadence_train::data::{holdout_sha256, verify, verify_holdout};
use cadence_train::validate::{Example, example, loss, training_loss};
use common::{convert_unit, dataset, games, scratch};

fn positions(seed: u64, count: usize) -> Vec<Board> {
    let mut rng = Rng::new(seed);
    (0..count)
        .map(|_| {
            let fen = if rng.below(2) == 0 {
                START_FEN.to_string()
            } else {
                dfrc_fen(rng.below(960) as u32, rng.below(960) as u32)
            };
            let mut board = Board::from_fen(&fen).expect("a start");
            for _ in 0..rng.below(90) {
                let legal = generate_legal(&board);
                let Some(&m) = legal.as_slice().get(rng.below(legal.len().max(1))) else {
                    break;
                };
                board.play(m);
            }
            board
        })
        .collect()
}

/// The decoded FEN goes through the trainer's own parser, which must give back the record the run
/// trained on.
#[test]
fn a_holdout_record_reads_back_as_the_position_it_trained_on() {
    let mut rng = Rng::new(9);
    let mut black = 0;
    for board in positions(31, 600) {
        let score = i16::try_from(rng.below(2_001)).expect("small") - 1_000;
        let result = u8::try_from(rng.below(3)).expect("small");
        let record = encode(&board, score, result);
        let decoded = example(&record).expect("a record decodes");
        assert_eq!((decoded.score, decoded.result), (score, result));
        let spelled = ["0.0", "0.5", "1.0"][usize::from(result)];
        let parsed: ChessBoard = format!("{} | {score} | {spelled}", decoded.fen)
            .parse()
            .unwrap_or_else(|e| panic!("{}: {e}", decoded.fen));
        let mut occupancy = [0; 8];
        occupancy.copy_from_slice(&record[..8]);
        assert_eq!(
            parsed.occ,
            u64::from_le_bytes(occupancy),
            "{}",
            board.to_fen(FenStyle::Shredder)
        );
        assert_eq!(
            &parsed.pcs[..],
            &record[8..24],
            "{}",
            board.to_fen(FenStyle::Shredder)
        );
        assert_eq!((parsed.score, parsed.result), (score, result));
        black += usize::from(board.side_to_move() == cadence_core::Colour::Black);
    }
    assert!(black > 150, "{black} of 600 with Black to move");
}

#[test]
fn a_record_naming_no_piece_is_refused() {
    let mut record = encode(&Board::from_fen(START_FEN).expect("a start"), 0, 1);
    record[8] = 0x7;
    assert!(example(&record).is_err());
    let mut record = encode(&Board::from_fen(START_FEN).expect("a start"), 0, 1);
    record[26] = 3;
    assert!(example(&record).is_err());
}

#[test]
fn the_loss_is_the_trainers() {
    let example = |score, result| Example {
        fen: String::new(),
        score,
        result,
    };
    assert!((loss(0.0, &example(0, 2), 1.0, 400.0) - 0.25).abs() < 1e-12);
    assert!(loss(0.0, &example(0, 1), 0.0, 400.0).abs() < 1e-12);
    assert!(loss(0.0, &example(0, 1), 0.75, 400.0).abs() < 1e-12);
    assert!(loss(20.0, &example(0, 2), 1.0, 400.0) < 1e-12);
    let target: f64 = 0.75 + 0.25 / (1.0 + (-1.0_f64).exp());
    let want = (0.5 - target) * (0.5 - target);
    assert!((loss(0.0, &example(400, 2), 0.75, 400.0) - want).abs() < 1e-12);
}

#[test]
fn the_training_loss_is_the_logged_superbatchs_mean() {
    let log = "1,0,0.08\n1,32,0.07\n2,0,0.06\n2,436,0.05\n";
    assert!((training_loss(log, 1).expect("logged") - 0.075).abs() < 1e-12);
    assert!((training_loss(log, 2).expect("logged") - 0.055).abs() < 1e-12);
    assert_eq!(training_loss(log, 3), None);
}

fn train(args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_cadence-train"))
        .args(args)
        .output()
        .expect("cadence-train runs");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

fn path(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[test]
fn a_book_conversion_names_its_holdout() {
    let dir = scratch("book-holdout");
    let book = dir.join("set.book");
    let mut lines = String::new();
    for board in positions(41, 40) {
        let _ = writeln!(lines, "{} [0.5]", board.to_fen(FenStyle::XFen));
    }
    std::fs::write(&book, lines).expect("writes");
    let records = dir.join("set.bin");
    let (ok, text) = train(&[
        "book",
        "--in",
        &path(&book),
        "--out",
        &path(&records),
        "--seed",
        "1",
        "--every",
        "4",
    ]);
    assert!(ok, "{text}");
    let (holdout, manifest) = (dir.join("set.bin.holdout"), dir.join("set.bin.manifest"));
    assert_eq!(std::fs::metadata(&holdout).expect("written").len(), 10 * 32);
    assert_eq!(std::fs::metadata(&records).expect("written").len(), 30 * 32);
    let text = std::fs::read_to_string(&manifest).expect("a manifest");
    assert!(holdout_sha256(&text).is_ok(), "{text}");
    assert_eq!(verify_holdout(&holdout, &[&manifest]), Ok(()));
    assert!(verify_holdout(&records, &[&manifest]).is_err());
    assert!(verify(&[&holdout], &[&manifest]).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn run_and_validate_refuse_before_building_a_trainer() {
    let dir = scratch("validate-refuses");
    let a = convert_unit(
        &dataset(&dir.join("a"), 5, &[games(21, 30, |_| 0)]),
        &dir.join("out-a"),
    );
    let b = convert_unit(
        &dataset(&dir.join("b"), 6, &[games(22, 30, |_| 0)]),
        &dir.join("out-b"),
    );
    let (train_a, holdout_a, manifest_a) = (
        a.join("train.bin"),
        a.join("holdout.bin"),
        a.join("MANIFEST.tsv"),
    );
    let checkpoints = dir.join("checkpoints");
    let run = |holdout: Option<&Path>| {
        let mut args = vec![
            "run".to_string(),
            "--data".into(),
            path(&train_a),
            "--manifest".into(),
            path(&manifest_a),
        ];
        if let Some(h) = holdout {
            args.extend(["--holdout".to_string(), path(h)]);
        }
        args.extend([
            "--out".to_string(),
            path(&checkpoints),
            "--id".into(),
            "refused".into(),
        ]);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        train(&args)
    };
    let (ok, text) = run(None);
    assert!(!ok && text.contains("--holdout"), "{text}");
    let (ok, text) = run(Some(&b.join("holdout.bin")));
    assert!(!ok && text.contains("is not the holdout split"), "{text}");
    assert!(!text.contains("Training Preamble"), "{text}");
    assert!(!checkpoints.exists());
    let (ok, text) = train(&[
        "validate",
        "--checkpoint",
        &path(&dir),
        "--holdout",
        &path(&holdout_a),
        "--manifest",
        &path(&manifest_a),
    ]);
    assert!(
        !ok && text.contains("is not a checkpoint the trainer saved"),
        "{text}"
    );
    assert!(!text.contains("Training Preamble"), "{text}");
    let saved = dir.join("unrecorded").join("net-10");
    std::fs::create_dir_all(saved.join("optimiser_state")).expect("a checkpoint directory");
    let (ok, text) = train(&[
        "validate",
        "--checkpoint",
        &path(&saved),
        "--holdout",
        &path(&holdout_a),
        "--manifest",
        &path(&manifest_a),
    ]);
    assert!(
        !ok && text.contains("the run's result share is not known"),
        "{text}"
    );
    assert!(!text.contains("Training Preamble"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn every_command_refuses_an_option_it_does_not_read() {
    for command in ["run", "validate", "export", "book", "overfit", "eval"] {
        let (ok, text) = train(&[command, "--result-shaer", "0.3"]);
        let named = text.contains("has no option `--result-shaer`");
        assert!(!ok && named, "{command}: {text}");
    }
    let (ok, text) = train(&["run", "--score-share", "0.3"]);
    let named = text.contains("`run` has no option `--score-share`");
    assert!(!ok && named, "{text}");
    let (ok, text) = train(&["run", "--from", "a", "--from", "b"]);
    let named = text.contains("--from is given more than once");
    assert!(!ok && named, "{text}");
    let out = path(&std::env::temp_dir().join("cadence-overfit-unread"));
    let (ok, text) = train(&["overfit", "--out", &out, "--verify", "full"]);
    let named = text.contains("overfit reads --verify only with --data");
    assert!(!ok && named, "{text}");
}
