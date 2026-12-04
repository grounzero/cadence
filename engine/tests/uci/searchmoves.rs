// SPDX-License-Identifier: GPL-3.0-or-later

//! searchmoves and mate.

use cadence_core::START_FEN;

use super::assert_bestmove_legal;
use crate::support::{Engine, bestmove, talk};

// ---------------------------------------------------------------------------
// searchmoves and mate
// ---------------------------------------------------------------------------

/// Waits for `bestmove` before quitting, so the search runs to its depth and the lines are there to
/// read: a `quit` sent with the `go` stops it before its first iteration.
#[test]
fn go_searchmoves_searches_only_the_moves_named() {
    for threads in [1, 4] {
        let (_, lines) = Engine::go_within(
            &[
                &format!("setoption name Threads value {threads}"),
                "position startpos",
            ],
            "go depth 5 searchmoves a2a3 h2h3",
            std::time::Duration::from_secs(20),
        );
        let out = lines.join("\n");
        let best = bestmove(&out);
        assert!(
            best == "a2a3" || best == "h2h3",
            "threads {threads}: {out:?}"
        );
        assert!(
            out.lines().any(|l| l.starts_with("info depth 5 ")),
            "threads {threads}: the search did not reach depth 5: {out:?}"
        );
        for line in out.lines().filter(|l| l.starts_with("info depth ")) {
            let first = line
                .split(" pv ")
                .nth(1)
                .and_then(|pv| pv.split(' ').next());
            assert!(matches!(first, Some("a2a3" | "h2h3")), "{line}");
        }
    }
}

#[test]
fn go_searchmoves_names_an_illegal_move_and_leaves_it_out() {
    let out = talk("position startpos\ngo depth 3 searchmoves e2e5 h2h3\nquit\n");
    assert!(
        out.lines()
            .any(|l| l.starts_with("info string") && l.contains("e2e5")),
        "{out:?}"
    );
    assert_eq!(bestmove(&out), "h2h3", "{out:?}");
}

/// A bare `searchmoves`, with no list after it, names no move to search, so the answer is the null
/// move, as for a list naming no legal move.
#[test]
fn a_bare_searchmoves_answers_the_null_move() {
    for go in ["go searchmoves depth 4", "go depth 4 searchmoves"] {
        let lines = Engine::go(&["position startpos"], go);
        assert_eq!(
            lines.last().map(String::as_str),
            Some("bestmove 0000"),
            "{go}: {lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("info string") && l.contains("searchmoves")),
            "{go}: {lines:?}"
        );
    }
}

/// With no other limit the search would run to its depth cap, so returning at all is the stop.
#[test]
fn go_mate_returns_once_the_mate_is_proved() {
    let (_, lines) = Engine::go_within(
        &["position fen 7k/8/5K2/8/8/8/8/Q7 w - - 0 1"],
        "go mate 2",
        std::time::Duration::from_secs(20),
    );
    let out = lines.join("\n");
    let last = out
        .lines()
        .rfind(|l| l.starts_with("info depth "))
        .unwrap_or_else(|| panic!("no info line: {out:?}"));
    assert!(
        last.contains(" score mate 1 ") || last.contains(" score mate 2 "),
        "{last}"
    );
    assert_bestmove_legal(&out, "7k/8/5K2/8/8/8/8/Q7 w - - 0 1", false);
}

/// With no mate within the limit `go mate` must not stop on it: the search runs to its other limit,
/// a depth here, and still answers. The second position mates in two and is asked for one.
#[test]
fn go_mate_with_no_mate_within_the_limit_runs_to_its_other_limit() {
    for (fen, go, depth) in [
        (START_FEN, "go mate 2 depth 4", 4),
        ("7k/8/5K2/8/8/8/8/Q7 w - - 0 1", "go mate 1 depth 5", 5),
    ] {
        let (_, lines) = Engine::go_within(
            &[&format!("position fen {fen}")],
            go,
            std::time::Duration::from_secs(20),
        );
        let out = lines.join("\n");
        let last = out
            .lines()
            .rfind(|l| l.starts_with("info depth "))
            .unwrap_or_else(|| panic!("{go}: no info line: {out:?}"));
        assert!(
            last.starts_with(&format!("info depth {depth} ")),
            "{go}: stopped before depth {depth}: {last}"
        );
        assert_bestmove_legal(&out, fen, false);
    }
}

#[test]
fn go_mate_one_plays_the_mate() {
    let (_, lines) = Engine::go_within(
        &["position fen 7k/8/6K1/8/8/8/8/1R6 w - - 0 1"],
        "go mate 1",
        std::time::Duration::from_secs(20),
    );
    assert_eq!(bestmove(&lines.join("\n")), "b1b8");
}
