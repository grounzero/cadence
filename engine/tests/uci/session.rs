// SPDX-License-Identifier: GPL-3.0-or-later

//! What the engine declares to a GUI, and the input it must survive: unknown commands, bytes that
//! are not text, and lines too long to read.

use std::process::Command;

use cadence_core::START_FEN;

use super::assert_bestmove_legal;
use crate::support::{self, Engine, talk, talk_bytes};

#[test]
fn uci_reports_identity() {
    let out = talk("uci\nquit\n");
    let lines: Vec<&str> = out.lines().collect();
    // Compared with `version::VERSION` and not with the package version, because a development
    // build reports its commit, which is how a GUI tells two builds apart.
    assert!(
        lines.contains(&format!("id name Cadence {}", cadence_engine::version::VERSION).as_str()),
        "no id name line in {lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.starts_with("id author ")),
        "no id author line in {lines:?}"
    );
    assert_eq!(
        lines.last(),
        Some(&"uciok"),
        "uciok must be the last line of the uci reply, in {lines:?}"
    );
}

/// Cute Chess and other GUIs offer a Chess960 game only to an engine that declares this option.
#[test]
fn uci_advertises_uci_chess960() {
    let out = talk("uci\nquit\n");
    assert!(
        out.lines()
            .any(|l| l == "option name UCI_Chess960 type check default false"),
        "no UCI_Chess960 option line in {out:?}"
    );
    let uciok = out.lines().position(|l| l == "uciok").expect("uciok");
    for (i, l) in out.lines().enumerate() {
        if l.starts_with("option ") {
            assert!(i < uciok, "option line after uciok: {l}");
        }
    }
}

/// A GUI shows each of these, and a rating list sets the overhead to suit its own connection.
#[test]
fn uci_advertises_move_overhead_clear_hash_and_the_about_string() {
    let out = talk("uci\nsetoption name Move Overhead value soon\nquit\n");
    let lines: Vec<&str> = out.lines().collect();
    let overhead = format!(
        "option name Move Overhead type spin default {} min 0 max {}",
        cadence_engine::time::MOVE_OVERHEAD_MS,
        cadence_engine::uci::MAX_MOVE_OVERHEAD_MS
    );
    assert!(
        lines.contains(&overhead.as_str()),
        "no {overhead:?} in {lines:?}"
    );
    assert!(
        lines.contains(&"option name Clear Hash type button"),
        "no Clear Hash in {lines:?}"
    );
    assert!(
        lines.iter().any(|l| l
            .starts_with("option name UCI_EngineAbout type string default Cadence ")
            && l.ends_with(env!("CARGO_PKG_REPOSITORY"))),
        "no UCI_EngineAbout naming the repository in {lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("info string setoption Move Overhead: `soon` is not a number")),
        "a non-number overhead was not refused aloud in {lines:?}"
    );
}

#[test]
fn isready_reports_readyok() {
    assert!(talk("isready\nquit\n").lines().any(|l| l == "readyok"));
}

#[test]
fn unknown_commands_are_ignored_not_fatal() {
    let out = talk("frobnicate the bishop\n\n   \nisready\nquit\n");
    assert!(out.lines().any(|l| l == "readyok"));
}

#[test]
fn quit_stops_reading() {
    let out = talk("quit\nisready\n");
    assert!(!out.contains("readyok"), "kept reading past quit: {out:?}");
}

#[test]
fn end_of_input_exits_cleanly() {
    // With no commands the engine prints its banner and exits with 0, so running it alone is a
    // quick check that a build works.
    let out = talk("");
    assert!(out.starts_with("Cadence "), "no banner in {out:?}");
}

#[test]
fn unknown_subcommand_is_a_usage_error() {
    let out = Command::new(support::binary())
        .arg("frobnicate")
        .output()
        .expect("run cadence");
    assert_eq!(out.status.code(), Some(2), "expected a usage exit code");
    let err = String::from_utf8(out.stderr).expect("stderr is UTF-8");
    assert!(err.contains("unknown subcommand"), "{err:?}");
}

/// A reader that takes lines as text fails on a byte that is not UTF-8. If that were taken for the
/// end of input, the engine would exit without a word and a GUI could not say why.
#[test]
fn invalid_utf8_does_not_end_the_session() {
    let out = talk_bytes(b"\xff\nisready\nquit\n");
    assert!(
        out.lines().any(|l| l == "readyok"),
        "the session died on a stray byte: {out:?}"
    );
}

/// The path holds an accented letter in an old encoding, a byte that is not UTF-8. No such file
/// opens, and the session must go on.
#[test]
fn latin1_in_a_setoption_value_is_tolerated() {
    let out = talk_bytes(b"setoption name EvalFile value /opt/Jos\xe9/net.bin\nisready\nquit\n");
    assert!(
        out.lines().any(|l| l == "readyok"),
        "the session died on a Latin-1 path: {out:?}"
    );
}

/// The cases are a stray byte before a letter, an accented letter in a square's name, and one in a
/// `searchmoves` list. Each must be read as an illegal move.
#[test]
fn a_move_outside_ascii_is_refused_and_the_session_survives() {
    for input in [
        &b"position startpos moves \xffa\nisready\nquit\n"[..],
        "position startpos moves a\u{e9}1\nisready\nquit\n".as_bytes(),
        "position startpos\ngo depth 1 searchmoves a\u{e9}1\nisready\nquit\n".as_bytes(),
    ] {
        let out = talk_bytes(input);
        assert!(
            out.lines().any(|l| l == "readyok"),
            "the session died on {input:?}: {out:?}"
        );
    }
}

/// Longer lines are thrown away unread, so that a sender cannot make the engine use memory without
/// limit. The last line here has no newline, so it is the end of input that ends it.
#[test]
fn a_line_longer_than_a_mebibyte_is_discarded_with_an_info_string() {
    const CAP: usize = 1 << 20;
    let padded = |len: usize| format!("isready{}\n", " ".repeat(len - "isready".len()));
    let mut input = [padded(CAP), padded(CAP + 1), "isready\n".to_string()]
        .concat()
        .into_bytes();
    input.extend(std::iter::repeat_n(b'x', CAP + 1));
    let out = talk_bytes(&input);
    let discarded = format!("info string line discarded: longer than {CAP} bytes");
    let lines: Vec<&str> = out.lines().skip(1).collect();
    assert_eq!(
        lines,
        ["readyok", discarded.as_str(), "readyok", discarded.as_str()],
        "after the identity line"
    );
}

/// The buffer must not grow with the line that is thrown away.
#[test]
fn a_discarded_line_is_never_held() {
    use cadence_engine::uci::{Line, read_line};
    let data = [vec![b'x'; 1 << 20], b"\nisready\n".to_vec()].concat();
    let mut input = std::io::BufReader::with_capacity(4, &data[..]);
    let mut line = Vec::new();
    let mut next = |line: &mut Vec<u8>| read_line(&mut input, line, 8).expect("reads");
    assert_eq!(next(&mut line), Line::TooLong);
    assert!(line.capacity() <= 64, "held {} bytes", line.capacity());
    assert_eq!(next(&mut line), Line::Read);
    assert_eq!(line, b"isready\n");
    assert_eq!(next(&mut line), Line::End);
}

/// A `position` line too long to read has failed as any other can, so no `go` may search the board
/// an earlier line left. Blanks before the word, more than are kept of a discarded line, must not
/// hide it.
#[test]
fn a_position_line_too_long_to_read_fails_the_position() {
    const CAP: usize = 1 << 20;
    for lead in ["", &" ".repeat(64), &format!("\u{feff}{}", "\t".repeat(64))] {
        let mut long = format!("{lead}position startpos moves");
        while long.len() <= CAP {
            long.push_str(" g1f3 g8f6 f3g1 f6g8");
        }
        let mut e = Engine::spawn();
        e.send("position startpos moves e2e4");
        e.send(&long);
        e.send("go depth 1");
        let lines = e.read_until("bestmove ");
        assert_eq!(
            lines.last().map(String::as_str),
            Some("bestmove 0000"),
            "{} leading bytes: {lines:?}",
            lead.len()
        );
        e.send("position startpos");
        e.send("go depth 1");
        let out = e.read_until("bestmove ").join("\n");
        assert_bestmove_legal(&out, START_FEN, false);
        e.quit();
    }
}

/// Some editors and pipes put a byte-order mark first, and it is not part of the command after it.
#[test]
fn a_byte_order_mark_before_a_command_is_ignored() {
    let out = talk("\u{feff}uci\n\u{feff}isready\nquit\n");
    assert!(out.lines().any(|l| l == "uciok"), "{out:?}");
    assert!(out.lines().any(|l| l == "readyok"), "{out:?}");
    let out = talk("\u{feff}position startpos moves e2e4\n\u{feff}go depth 1\n");
    assert_bestmove_legal(
        &out,
        "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1",
        false,
    );
}
