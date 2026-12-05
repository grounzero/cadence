// SPDX-License-Identifier: GPL-3.0-or-later

//! Deepening and determinism, what the GUI sees, and acceptance.

use cadence_core::{Colour, Move, START_FEN, generate_legal, parse_uci, to_uci};
use cadence_engine::position::Position;
use cadence_engine::search::Limits;

use super::sample;
use crate::support::{
    self, Outcome, Rng, Searched, board, play_game, random_mover, searched as search,
};

// ---------------------------------------------------------------------------
// Deepening and determinism
// ---------------------------------------------------------------------------

#[test]
fn deepening_searches_more_and_reports_the_depth_reached() {
    for fen in [
        START_FEN.to_string(),
        support::standard_fen("kiwipete"),
        support::dfrc_arrays()[3].2.clone(),
    ] {
        let mut prev = 0;
        for depth in 1..=4 {
            let r = search(&mut support::position(&fen), Limits::depth(depth));
            assert_eq!(r.depth, depth, "{fen} depth {depth}: reported {}", r.depth);
            assert!(
                r.nodes > prev,
                "{fen} depth {depth}: {} nodes after {prev}",
                r.nodes
            );
            assert!(!r.best.is_null(), "{fen} depth {depth}: no move");
            assert!(
                !r.pv.is_empty() && r.pv[0] == r.best,
                "{fen} depth {depth}: pv {:?}",
                r.pv
            );
            prev = r.nodes;
        }
    }
}

/// In a different order of positions the second time, so nothing carried between searches could
/// hide.
#[test]
fn the_same_position_and_depth_give_the_same_move_score_and_node_count() {
    let fens = sample();
    let first: Vec<Searched> = fens
        .iter()
        .map(|f| search(&mut support::position(f), Limits::depth(3)))
        .collect();
    let mut again: Vec<Option<Searched>> = vec![None; fens.len()];
    for (i, f) in fens.iter().enumerate().rev() {
        again[i] = Some(search(&mut support::position(f), Limits::depth(3)));
    }
    for (i, f) in fens.iter().enumerate() {
        assert_eq!(Some(&first[i]), again[i].as_ref(), "{f}");
    }
    // And the same board searched twice in a row.
    let mut b = support::position(&support::standard_fen("kiwipete"));
    let a = search(&mut b, Limits::depth(4));
    let c = search(&mut b, Limits::depth(4));
    assert_eq!(a, c);
    assert_eq!(b.ply(), 0, "the search left moves on the stack");
}

#[test]
fn the_binary_gives_the_same_answer_in_two_processes() {
    let fen = support::standard_fen("kiwipete");
    let position = format!("position fen {fen}");
    let a = support::Engine::go(&[&position], "go depth 4").join("\n");
    let b = support::Engine::go(&[&position], "go depth 4").join("\n");
    assert_eq!(support::bestmove(&a), support::bestmove(&b));
    let nodes = |out: &str| -> u64 {
        let line = out
            .lines()
            .rfind(|l| l.starts_with("info depth 4 "))
            .unwrap_or_else(|| panic!("no `info depth 4` in {out:?}"));
        let mut it = line.split_whitespace();
        while let Some(tok) = it.next() {
            if tok == "nodes" {
                return it.next().and_then(|n| n.parse().ok()).expect("nodes value");
            }
        }
        panic!("no nodes on {line}");
    };
    assert_eq!(nodes(&a), nodes(&b));
    assert!(
        nodes(&a) > 1000,
        "{} nodes at depth 4 is not a search",
        nodes(&a)
    );
}

// ---------------------------------------------------------------------------
// What the GUI sees
// ---------------------------------------------------------------------------

#[test]
fn info_lines_report_each_iteration_and_agree_with_bestmove() {
    let fen = support::standard_fen("kiwipete");
    let out = support::Engine::go(&[&format!("position fen {fen}")], "go depth 3").join("\n");
    let infos: Vec<&str> = out
        .lines()
        .filter(|l| l.starts_with("info depth "))
        .collect();
    assert_eq!(infos.len(), 3, "{out}");
    let mut last_nodes = 0u64;
    let mut last_pv: Vec<String> = Vec::new();
    for (i, line) in infos.iter().enumerate() {
        let toks: Vec<&str> = line.split_whitespace().collect();
        let field = |name: &str| -> Option<String> {
            toks.iter()
                .position(|t| *t == name)
                .and_then(|p| toks.get(p + 1))
                .map(|s| (*s).to_string())
        };
        assert_eq!(
            field("depth").as_deref(),
            Some((i + 1).to_string().as_str()),
            "{line}"
        );
        let kind = field("score").expect("score");
        assert!(kind == "cp" || kind == "mate", "{line}");
        let nodes: u64 = field("nodes").and_then(|n| n.parse().ok()).expect("nodes");
        assert!(nodes >= last_nodes, "{line}");
        last_nodes = nodes;
        let _: u64 = field("nps").and_then(|n| n.parse().ok()).expect("nps");
        let _: u64 = field("time").and_then(|n| n.parse().ok()).expect("time");
        let pv_at = toks.iter().position(|t| *t == "pv").expect("pv");
        last_pv = toks[pv_at + 1..].iter().map(|s| (*s).to_string()).collect();
        assert!(!last_pv.is_empty(), "{line}");
        // Every pv move is legal in sequence.
        let mut b = board(&fen);
        for u in &last_pv {
            let m = parse_uci(&generate_legal(&b), u)
                .unwrap_or_else(|| panic!("pv move {u} illegal: {line}"));
            b.make_move(m);
        }
    }
    assert_eq!(support::bestmove(&out), last_pv[0]);
}

#[test]
fn a_mate_is_reported_as_mate_and_spelled_per_the_option() {
    let out = support::Engine::go(
        &["position fen 7k/8/6K1/8/8/8/8/1R6 w - - 0 1"],
        "go depth 3",
    )
    .join("\n");
    assert!(
        out.lines()
            .any(|l| l.starts_with("info depth ") && l.contains("score mate 1")),
        "{out}"
    );
    assert_eq!(support::bestmove(&out), "b1b8");
    // A DFRC position whose best move is a castle, spelled both ways.
    let fen = "1k6/8/8/8/8/8/8/R3K1R1 w GA - 0 1";
    let b = board(fen);
    let legal = generate_legal(&b);
    for chess960 in [false, true] {
        let out = support::Engine::go(
            &[
                &format!("setoption name UCI_Chess960 value {chess960}"),
                &format!("position fen {fen}"),
            ],
            "go depth 2",
        )
        .join("\n");
        let bm = support::bestmove(&out);
        let m = parse_uci(&legal, &bm).unwrap_or_else(|| panic!("{bm} illegal"));
        assert_eq!(
            bm,
            to_uci(m, &legal, chess960),
            "spelling under chess960={chess960}"
        );
    }
}

// ---------------------------------------------------------------------------
// Acceptance
// ---------------------------------------------------------------------------

fn engine_player(depth: u32, nodes: &mut u64) -> impl FnMut(&mut Position) -> Move + '_ {
    move |b: &mut Position| {
        let r = search(b, Limits::depth(depth));
        *nodes += r.nodes;
        r.best
    }
}

#[test]
fn a_legal_game_to_completion_against_itself_standard_and_dfrc() {
    let arrays = support::dfrc_arrays();
    for fen in [
        START_FEN.to_string(),
        arrays[0].2.clone(),
        arrays[7].2.clone(),
    ] {
        let mut nw = 0;
        let mut nb = 0;
        let (outcome, moves) = play_game(
            &fen,
            &mut engine_player(3, &mut nw),
            &mut engine_player(3, &mut nb),
            400,
        );
        println!(
            "{fen}: {outcome:?} after {} plies, {} nodes",
            moves.len(),
            nw + nb
        );
        assert!(moves.len() >= 20, "{fen}: over after {} plies", moves.len());
        assert_ne!(
            outcome,
            Outcome::Cap,
            "{fen}: the game did not end in 400 plies"
        );
    }
}

/// `beats_a_random_mover_at_depth_five` is the same nearer playing depth, ignored and run by hand
/// in release.
#[test]
fn beats_a_random_mover_a_hundred_times() {
    let (won, played, plies) = versus_random(100, 3);
    println!("{won}/{played} in {plies} plies");
    assert_eq!(won, played);
}

#[test]
#[ignore = "the acceptance run at depth five: run in release"]
fn beats_a_random_mover_at_depth_five() {
    let (won, played, plies) = versus_random(100, 5);
    println!("{won}/{played} in {plies} plies");
    assert_eq!(won, played);
}

/// Returns wins, games and total plies.
fn versus_random(games: usize, depth: u32) -> (usize, usize, usize) {
    let mut won = 0;
    let mut plies = 0;
    for g in 0..games {
        let mut rng = Rng::new(0x5EED_0000 + g as u64);
        let mut nodes = 0;
        let engine_is_white = g % 2 == 0;
        let (outcome, moves) = if engine_is_white {
            play_game(
                START_FEN,
                &mut engine_player(depth, &mut nodes),
                &mut random_mover(&mut rng),
                600,
            )
        } else {
            play_game(
                START_FEN,
                &mut random_mover(&mut rng),
                &mut engine_player(depth, &mut nodes),
                600,
            )
        };
        plies += moves.len();
        let us = if engine_is_white {
            Colour::White
        } else {
            Colour::Black
        };
        if outcome == Outcome::Mate(us) {
            won += 1;
        } else {
            println!("game {g}: {outcome:?} after {} plies", moves.len());
        }
    }
    (won, games, plies)
}
