// SPDX-License-Identifier: GPL-3.0-or-later

//! The command line: the packed writer, the usage and the walk subcommand.

use std::process::{Command, Stdio};

use cadence_core::{generate_legal, parse_uci};
#[cfg(not(feature = "packed-datagen"))]
use cadence_engine::datagen;
use cadence_engine::datagen::game;
use cadence_engine::position::Position;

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
        let score = s.map_or_else(|| "none".to_string(), |s| s.to_string());
        writeln!(want, "2 {ply} {} {score}", m.to_uci_chess960()).expect("a string");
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
