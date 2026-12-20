// SPDX-License-Identifier: GPL-3.0-or-later

//! The command line: the packed writer, the usage and the walk subcommand.

use std::process::{Command, Stdio};

use cadence_core::{generate_legal, parse_uci};
#[cfg(not(feature = "packed-datagen"))]
use cadence_engine::datagen;
use cadence_engine::datagen::game;
use cadence_engine::position::Position;
use cadence_nnue::{AnyNetwork, Network, Provenance};

use super::table;
use crate::support::{self, board};

/// A build without the feature carries none of the packed writer, and says so.
#[cfg(not(feature = "packed-datagen"))]
#[test]
fn the_packed_writer_is_off_by_default() {
    for args in [
        &["run", "--out", "x", "--run-seed", "1"][..],
        &["repair", "x.cdg.tmp"][..],
        &["verify", "x.cdg"][..],
        &["values", "x.cdg", "--what", "handcrafted", "--out", "y"][..],
    ] {
        let out = Command::new(support::binary())
            .arg("datagen")
            .args(args)
            .output()
            .expect("runs");
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(datagen::WITHOUT_PACKED), "{err}");
    }
}

/// The usage answers a command line that does not parse, not work that failed.
#[test]
fn the_usage_is_printed_only_for_an_argument_error() {
    let stderr = |args: &[&str], lines: &str| {
        let mut child = Command::new(support::binary())
            .args(["datagen", "walk"])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("runs");
        {
            use std::io::Write as _;
            let mut stdin = child.stdin.take().expect("a stdin");
            stdin.write_all(lines.as_bytes()).expect("written");
        }
        let out = child.wait_with_output().expect("finishes");
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        String::from_utf8(out.stderr).expect("utf-8")
    };
    let argument = stderr(&["--no-such-option"], "");
    let work = stderr(&["--handcrafted"], "not a position\n");
    assert!(argument.contains("usage:"), "{argument}");
    assert!(work.contains("line 1"), "{work}");
    assert!(!work.contains("usage:"), "{work}");
}

// The walk
// ---------------------------------------------------------------------------

/// The subcommand prints, for each line read, one line a search of `game::walk`: the line's number,
/// the ply, the move and the score.
#[test]
fn the_walk_subcommand_prints_what_datagen_s_search_finds_along_a_line() {
    let fen = "r1bqkbnr/pppp1ppp/2n5/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R w KQkq - 2 3";
    let nodes = 2_000;
    let mut child = Command::new(support::binary())
        .args(["datagen", "walk", "--nodes", "2000", "--handcrafted"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("runs");
    {
        use std::io::Write as _;
        let mut stdin = child.stdin.take().expect("a stdin");
        writeln!(stdin, "# a comment, skipped").expect("written");
        writeln!(stdin, "{fen} moves f1c4 g8f6").expect("written");
    }
    let out = child.wait_with_output().expect("finishes");
    assert!(out.status.success(), "{out:?}");

    let start = board(fen);
    let mut line = board(fen);
    let mut moves = Vec::new();
    for text in ["f1c4", "g8f6"] {
        let m = parse_uci(&generate_legal(&line), text).expect("a legal move");
        line.play(m);
        moves.push(m);
    }
    let walked = game::walk(
        &mut Position::new(start),
        &moves,
        nodes,
        &table(),
        game::Switches::default(),
    );
    assert_eq!(
        walked.len(),
        3,
        "a search before each move and after the last"
    );
    let mut want = String::new();
    for (ply, (m, s)) in walked.iter().enumerate() {
        use std::fmt::Write as _;
        let score = s.map_or_else(|| "none".to_string(), |l| l.score().to_string());
        writeln!(want, "2 {ply} {} {score}", m.to_uci_chess960()).expect("a string");
    }
    assert_eq!(String::from_utf8(out.stdout).expect("utf-8"), want);
}

/// With `--net`, the walk searches with the named file's net, as `game::walk` does with it; beside
/// `--handcrafted` it is refused as a command line that does not parse.
#[test]
fn the_walk_subcommand_searches_with_a_named_net() {
    let dir = support::Scratch::new("walk-net");
    let file = dir.join("net.cdnn");
    let bytes = Network::seeded(5, Provenance::SelfPlay).to_bytes();
    std::fs::write(&file, &bytes).expect("writes");
    let net = AnyNetwork::for_datagen(&bytes).expect("a self-play net");
    let fen = "r1bqkbnr/pppp1ppp/2n5/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R w KQkq - 2 3";
    let path = file.to_str().expect("a path");
    let mut child = Command::new(support::binary())
        .args(["datagen", "walk", "--nodes", "2000", "--net", path])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("runs");
    {
        use std::io::Write as _;
        let mut stdin = child.stdin.take().expect("a stdin");
        writeln!(stdin, "{fen} moves f1c4").expect("written");
    }
    let out = child.wait_with_output().expect("finishes");
    let both = Command::new(support::binary())
        .args(["datagen", "walk", "--handcrafted", "--net", path])
        .output()
        .expect("runs");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(both.status.code(), Some(2), "{both:?}");
    let usage = String::from_utf8_lossy(&both.stderr);
    assert!(usage.contains("usage:"), "{usage}");
    let m = parse_uci(&generate_legal(&board(fen)), "f1c4").expect("a legal move");
    let walked = game::walk(
        &mut Position::scored_by(board(fen), Some(net)),
        &[m],
        2_000,
        &table(),
        game::Switches::default(),
    );
    let mut want = String::new();
    for (ply, (m, s)) in walked.iter().enumerate() {
        use std::fmt::Write as _;
        let score = s.map_or_else(|| "none".to_string(), |l| l.score().to_string());
        writeln!(want, "1 {ply} {} {score}", m.to_uci_chess960()).expect("a string");
    }
    assert_eq!(String::from_utf8(out.stdout).expect("utf-8"), want);
}

/// A count of no nodes is refused with the usage, as any datagen command line that does not
/// parse is.
#[test]
fn the_walk_subcommand_refuses_a_count_of_no_nodes() {
    let out = Command::new(support::binary())
        .args(["datagen", "walk", "--nodes", "0"])
        .stdin(Stdio::null())
        .output()
        .expect("runs");
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}
