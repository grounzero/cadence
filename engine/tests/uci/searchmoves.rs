// SPDX-License-Identifier: GPL-3.0-or-later

//! `go searchmoves`, which limits the root to the moves named, and `go mate`, which stops once a
//! mate is proved.

use cadence_core::START_FEN;

use super::assert_bestmove_legal;
use crate::support::{Engine, bestmove, talk};

/// Waits for `bestmove` before quitting, because a `quit` sent with the `go` would stop the search
/// before its first iteration.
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

/// `searchmoves` with no list after it names no move to search, as a list of illegal moves names
/// none.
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

/// With no other limit the search would run to the deepest depth there is, so returning at all
/// shows that the mate stopped it.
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

/// A mate longer than the one asked for must not stop the search. The second position is a mate in
/// two, and its `go` asks for a mate in one.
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
