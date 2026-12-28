// SPDX-License-Identifier: GPL-3.0-or-later

//! `UCI_Elo` sets a strength level and `UCI_LimitStrength` switches it on. With the switch off the
//! tests compare node counts as well as moves, because two different searches can choose the same
//! move by chance.

mod support;

use cadence_engine::level::{self, MAX_ELO, MIN_ELO};
use support::{Engine, talk};

/// Middlegames, so that each has enough moves for a level to choose among and some of them are
/// clearly worse than the best.
const FENS: [&str; 4] = [
    "r4rk1/1pp1qppp/p1np1n2/2b1p1B1/2B1P1b1/P1NP1N2/1PP1QPPP/R4RK1 w - - 0 10",
    "r2q1rk1/1b1nbppp/pp1ppn2/8/2PNP3/1PN1B3/P2QBPPP/R4RK1 w - - 0 12",
    "2rq1rk1/pb2bppp/1pn1pn2/8/2BP4/2N1PN2/PPQ2PPP/2R2RK1 w - - 0 12",
    "rn1qkbnr/pp2pppp/2p5/3pPb2/3P4/8/PPP2PPP/RNBQKBNR w KQkq - 1 4",
];

/// Four more positions for the sampling test: the first four in the bench list that are not in
/// `FENS` or in check and have at least 30 legal moves and most of their material. No evaluation
/// had a part in choosing them.
const SAMPLING_FENS: [&str; 4] = [
    "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
    "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R b KQkq - 0 1",
    "rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8",
    "r1bqkbnr/pppp1ppp/2n5/1B2p3/4P3/5N2/PPPP1PPP/RNBQK2R b KQkq - 3 3",
];

/// Deep enough for the root's lines to have different scores, and still quick in a debug build.
const GATE_DEPTH: u32 = 7;

/// Enough for several iterations, and it stops the search in the middle of one, as the clock or a
/// `stop` can in a real game.
const GATE_NODES: u64 = 300_000;

fn rungs() -> Vec<u32> {
    level::LADDER.iter().map(|rung| rung.elo).collect()
}

/// Sends one line at a time, because a `quit` waiting behind the `go` would stop the search before
/// it reports.
fn search(fen: &str, setup: &[&str]) -> Vec<String> {
    let mut lines: Vec<&str> = setup.to_vec();
    let position = format!("position fen {fen}");
    lines.push(&position);
    let (_, out) = Engine::go_within(
        &lines,
        &format!("go depth {GATE_DEPTH}"),
        std::time::Duration::from_secs(60),
    );
    out
}

fn played(out: &[String]) -> String {
    let Some(rest) = out.iter().find_map(|l| l.strip_prefix("bestmove ")) else {
        panic!("no bestmove line in {out:?}")
    };
    rest.split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string()
}

fn search_to_node_limit(fen: &str, setup: &[&str]) -> Vec<String> {
    let mut lines: Vec<&str> = setup.to_vec();
    let position = format!("position fen {fen}");
    lines.push(&position);
    let (_, out) = Engine::go_within(
        &lines,
        &format!("go nodes {GATE_NODES}"),
        std::time::Duration::from_secs(60),
    );
    out
}

fn level_on(elo: u32) -> [String; 2] {
    [
        "setoption name UCI_LimitStrength value true".to_string(),
        format!("setoption name UCI_Elo value {elo}"),
    ]
}

/// The move number changes which candidate is drawn and nothing about the search.
fn with_later_move_number(fen: &str, later: u32) -> String {
    let mut fields: Vec<String> = fen.split_whitespace().map(str::to_string).collect();
    let number: u32 = fields[5].parse().expect("a move number");
    fields[5] = (number + later).to_string();
    fields.join(" ")
}

fn as_refs(lines: &[String]) -> Vec<&str> {
    lines.iter().map(String::as_str).collect()
}

fn nodes(out: &[String]) -> u64 {
    out.iter()
        .filter(|l| l.starts_with("info depth"))
        .filter_map(|l| {
            let parts: Vec<&str> = l.split_whitespace().collect();
            let i = parts.iter().position(|p| *p == "nodes")?;
            parts.get(i + 1)?.parse().ok()
        })
        .next_back()
        .unwrap_or_else(|| panic!("no nodes field in {out:?}"))
}

/// The moves the level chose among, best first.
fn candidate_moves(out: &[String]) -> Vec<String> {
    out.iter()
        .filter_map(|l| l.strip_prefix("info string candidate "))
        .filter_map(|rest| rest.split_whitespace().nth(1))
        .map(str::to_string)
        .collect()
}

#[test]
fn uci_advertises_the_strength_pair() {
    let out = talk("uci\nquit\n");
    let lines: Vec<&str> = out.lines().collect();
    assert!(
        lines.contains(&"option name UCI_LimitStrength type check default false"),
        "no UCI_LimitStrength line in {lines:?}"
    );
    assert!(
        lines.contains(
            &format!("option name UCI_Elo type spin default {MAX_ELO} min {MIN_ELO} max {MAX_ELO}")
                .as_str()
        ),
        "no UCI_Elo line in {lines:?}"
    );
}

#[test]
fn the_number_is_inert_at_every_value_while_the_gate_is_off() {
    for fen in FENS {
        let base = search(fen, &[]);
        let (want_nodes, want_move) = (nodes(&base), played(&base));
        for elo in rungs() {
            let got = search(fen, &[&format!("setoption name UCI_Elo value {elo}")]);
            assert_eq!(
                nodes(&got),
                want_nodes,
                "UCI_Elo {elo} moved the node count with the gate off, on {fen}"
            );
            assert_eq!(
                played(&got),
                want_move,
                "UCI_Elo {elo} moved the move with the gate off, on {fen}"
            );
        }
    }
}

/// `UCI_Elo` starts at the highest level, so the switch alone must play as that level does. Every
/// level chooses among the same candidates, so only the moves played tell two levels apart.
#[test]
fn the_gate_alone_takes_the_top_of_the_ladder() {
    let choices = |setup: &[&str]| {
        FENS.map(|fen| {
            let out = search(fen, setup);
            (candidate_moves(&out), played(&out))
        })
    };
    let alone = choices(&["setoption name UCI_LimitStrength value true"]);
    let top = choices(&as_refs(&level_on(MAX_ELO)));
    let bottom = choices(&as_refs(&level_on(MIN_ELO)));
    assert_eq!(alone, top, "the gate alone did not play as the top rung");
    assert_ne!(
        alone, bottom,
        "the two ends of the ladder play the same here, so this could not tell them apart"
    );
}

/// A level always searches on one thread and with its own number of lines, whatever `Threads` and
/// `MultiPV` say. So the result must match the level alone, whichever option comes first.
#[test]
fn a_level_engages_beside_more_lines_or_threads_in_either_order() {
    let on = level_on(MIN_ELO);
    let alone = search(FENS[0], &as_refs(&on));
    for other in [
        "setoption name MultiPV value 4",
        "setoption name Threads value 2",
    ] {
        let mut other_first = vec![other.to_string()];
        other_first.extend(on.iter().cloned());
        let mut level_first = on.to_vec();
        level_first.push(other.to_string());
        for setup in [other_first, level_first] {
            let out = search(FENS[0], &as_refs(&setup));
            assert_eq!(
                candidate_moves(&out),
                candidate_moves(&alone),
                "{setup:?}: {out:?}"
            );
            assert_eq!(played(&out), played(&alone), "{setup:?}");
            assert_eq!(nodes(&out), nodes(&alone), "{setup:?}: not one thread");
            assert!(
                out.iter()
                    .filter(|l| l.starts_with("info depth"))
                    .all(|l| !l.contains(" multipv ")),
                "{setup:?}: more than one line printed: {out:?}"
            );
        }
    }
}

/// A level must override `MultiPV` without changing the value that was set.
#[test]
fn turning_a_level_off_restores_the_lines_it_overrode() {
    let mut setup = level_on(MIN_ELO).to_vec();
    setup.push("setoption name MultiPV value 4".to_string());
    setup.push("setoption name UCI_LimitStrength value false".to_string());
    let out = search(FENS[0], &as_refs(&setup));
    assert!(
        out.iter()
            .any(|l| l.starts_with("info depth") && l.contains(" multipv 4 ")),
        "MultiPV 4 was not kept under the level: {out:?}"
    );
}

/// A level that always played its best line would pass most of the other tests here.
#[test]
fn the_lowest_level_plays_a_move_the_search_did_not_prefer() {
    let on = level_on(MIN_ELO);
    let moved = FENS.iter().filter(|fen| {
        let best = played(&search(fen, &[]));
        played(&search(fen, &as_refs(&on))) != best
    });
    assert!(
        moved.count() > 0,
        "the lowest level played the best move on every position tried"
    );
}

/// The choice is seeded from the position, so that a move someone asks about can be reproduced.
#[test]
fn the_same_position_and_level_yield_the_same_move() {
    let on = level_on(MIN_ELO);
    for fen in FENS {
        let first = played(&search(fen, &as_refs(&on)));
        for _ in 0..2 {
            assert_eq!(
                played(&search(fen, &as_refs(&on))),
                first,
                "the same position and level played two different moves on {fen}"
            );
        }
    }
}

/// Drawing only from the reported lines is what limits how bad a level's move can be.
#[test]
fn a_sampled_move_is_always_one_of_the_reported_candidates() {
    for fen in FENS {
        for elo in rungs() {
            let out = search(fen, &as_refs(&level_on(elo)));
            let played = played(&out);
            let seen = candidate_moves(&out);
            assert!(
                seen.contains(&played),
                "level {elo} played {played}, which is in none of its lines, on {fen}"
            );
            assert!(
                seen.len() <= level::policy(elo).candidates,
                "level {elo} reported more lines than its candidate count, on {fen}"
            );
        }
    }
}

/// In a real game the search is stopped in the middle of an iteration, and a level that read its
/// unfinished lines would still pass every test at a fixed depth. Eight positions at four move
/// numbers give 32 draws, because with only eight a level can play its best line every time by
/// chance.
#[test]
fn a_level_samples_under_a_node_limit_as_well_as_a_fixed_depth() {
    for elo in rungs() {
        let mut deviated = 0;
        let mut counted = 0;
        for fen in FENS.iter().chain(&SAMPLING_FENS) {
            for later in [0, 10, 20, 30] {
                let fen = with_later_move_number(fen, later);
                let out = search_to_node_limit(&fen, &as_refs(&level_on(elo)));
                let seen = candidate_moves(&out);
                if seen.len() < 2 {
                    continue;
                }
                counted += 1;
                if played(&out) != seen[0] {
                    deviated += 1;
                }
            }
        }
        assert!(
            counted > 0,
            "level {elo} reported fewer than two lines on every draw, so the \
             node limit left it nothing to sample from"
        );
        assert!(
            deviated > 0,
            "level {elo} played its best line on all {counted} draws under a \
             node limit, so the level is inert wherever an iteration is cut short"
        );
    }
}

/// A program that shows the board can list these candidates and mark the one played, so the list
/// must be whole even when the search is cut short.
#[test]
fn a_level_reports_its_full_candidate_set_under_a_node_limit() {
    for elo in rungs() {
        let wanted = level::policy(elo).candidates;
        for fen in FENS {
            let out = search_to_node_limit(fen, &as_refs(&level_on(elo)));
            assert_eq!(
                candidate_moves(&out).len(),
                wanted,
                "level {elo} reported a short candidate set on {fen}"
            );
        }
    }
}

/// A level searches several lines although the GUI asked for one, so it prints one line for each
/// iteration and gives the candidates as text. The last line printed must start with the move
/// played.
#[test]
fn a_level_prints_the_lines_asked_for_and_the_move_it_plays() {
    let on = level_on(MIN_ELO);
    for fen in FENS {
        let out = search(fen, &as_refs(&on));
        let lines: Vec<&String> = out
            .iter()
            .filter(|l| l.starts_with("info depth") && l.contains(" pv "))
            .collect();
        assert!(
            lines.iter().all(|l| !l.contains(" multipv ")),
            "{fen}: {out:?}"
        );
        let Some(last) = lines.last() else {
            panic!("{fen}: no line in {out:?}");
        };
        let main = last
            .split(" pv ")
            .nth(1)
            .and_then(|pv| pv.split_whitespace().next());
        assert_eq!(main, Some(played(&out).as_str()), "{fen}: {out:?}");
        assert!(
            out.iter().any(|l| l.starts_with("info string candidate")),
            "{fen}: {out:?}"
        );
    }
}

/// `halving` is checked only to be above zero, because the levels are spaced by the loss expected
/// of a move and `halving` is worked out from that.
#[test]
fn the_policy_table_is_monotone_in_the_level() {
    let rungs = rungs();
    assert!(rungs.len() >= 2, "a ladder needs at least two rungs");
    assert_eq!(rungs.first().copied(), Some(MIN_ELO));
    assert_eq!(rungs.last().copied(), Some(MAX_ELO));
    for pair in rungs.windows(2) {
        let (low, high) = (level::policy(pair[0]), level::policy(pair[1]));
        assert!(pair[0] < pair[1], "the ladder is not ascending at {pair:?}");
        assert!(
            low.candidates >= high.candidates,
            "candidates rise with the level between {pair:?}"
        );
        assert!(
            low.margin >= high.margin,
            "the margin narrows as the level falls between {pair:?}"
        );
        assert!(
            low.halving > 0 && high.halving > 0,
            "a halving constant of zero divides by nothing, between {pair:?}"
        );
        assert!(
            low.candidates >= 2,
            "a rung that samples from one line samples nothing, at {pair:?}"
        );
    }
}

/// A GUI may send any value in the range, while the table holds only five levels.
#[test]
fn every_value_in_the_declared_range_resolves_to_a_rung() {
    for elo in (MIN_ELO..=MAX_ELO).step_by(50) {
        let policy = level::policy(elo);
        assert!(
            level::LADDER.iter().any(|rung| rung.policy == policy),
            "UCI_Elo {elo} resolved to a policy that is on no rung"
        );
    }
}
