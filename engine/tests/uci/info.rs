// SPDX-License-Identifier: GPL-3.0-or-later

//! The info fields a watcher reads.

use cadence_core::position::Board;
use cadence_core::{START_FEN, generate_legal, parse_uci};

use super::{field, iteration_lines};
use crate::support::{Engine, bestmove, talk};

// ---------------------------------------------------------------------------
// The info fields a watcher reads
// ---------------------------------------------------------------------------

/// Quiescence searches past the horizon, so on at least one iteration `seldepth` must exceed
/// `depth`, or it is `depth` under another name.
#[test]
fn iteration_lines_carry_a_seldepth_the_quiescence_search_pushes_past_the_depth() {
    let out = Engine::go(&["position startpos"], "go depth 10").join("\n");
    let lines: Vec<&str> = out
        .lines()
        .filter(|l| l.starts_with("info depth "))
        .collect();
    assert_eq!(lines.len(), 10, "{out}");
    let mut deeper = 0;
    for line in &lines {
        let depth: usize = field(line, "depth").unwrap_or_else(|| panic!("no depth on {line}"));
        let seldepth: usize =
            field(line, "seldepth").unwrap_or_else(|| panic!("no seldepth on {line}"));
        assert!(
            seldepth >= depth,
            "seldepth {seldepth} is above the horizon of a depth {depth} iteration: {line}"
        );
        assert!(seldepth <= cadence_core::MAX_PLY, "{line}");
        if seldepth > depth {
            deeper += 1;
        }
    }
    assert!(
        deeper > 0,
        "no iteration reached past its own depth, so `seldepth` is spelling `depth`: {out}"
    );
}

/// Both rising and falling are asserted, because either alone passes against a constant.
#[test]
fn hashfull_rises_within_a_search_and_ucinewgame_puts_it_back() {
    let permills = |lines: &[String]| -> Vec<u32> {
        lines
            .iter()
            .filter(|l| l.starts_with("info depth "))
            .map(|l| field(l, "hashfull").unwrap_or_else(|| panic!("no hashfull on {l}")))
            .collect()
    };
    let mut engine = Engine::spawn();
    engine.sync();
    engine.send("position startpos");
    engine.send("go depth 16");
    let filling = permills(&engine.read_until("bestmove "));
    assert_eq!(filling.len(), 16, "{filling:?}");
    for pair in filling.windows(2) {
        assert!(
            pair[1] >= pair[0],
            "hashfull fell from {} to {} inside one search: {filling:?}",
            pair[0],
            pair[1]
        );
    }
    for &permill in &filling {
        assert!(permill <= 1000, "hashfull {permill} is not a permill");
    }
    let filled = *filling.last().expect("an iteration");
    assert!(
        filled > 0,
        "a depth 16 search left the table reading empty: {filling:?}"
    );
    engine.send("ucinewgame");
    engine.send("position startpos");
    engine.send("go depth 1");
    let emptied = permills(&engine.read_until("bestmove "));
    assert!(
        emptied.first().is_some_and(|&p| p < filled),
        "ucinewgame emptied the table and hashfull went from {filled} to {emptied:?}"
    );
    engine.quit();
}

/// The button is `ucinewgame`'s table half, so the same rise and fall is asserted of it.
#[test]
fn clear_hash_empties_the_table() {
    let first_hashfull = |lines: &[String]| -> u32 {
        lines
            .iter()
            .filter(|l| l.starts_with("info depth "))
            .find_map(|l| field(l, "hashfull"))
            .expect("an info line with hashfull")
    };
    let last_hashfull = |lines: &[String]| -> u32 {
        lines
            .iter()
            .filter(|l| l.starts_with("info depth "))
            .rev()
            .find_map(|l| field(l, "hashfull"))
            .expect("an info line with hashfull")
    };
    let mut engine = Engine::spawn();
    engine.sync();
    engine.send("position startpos");
    engine.send("go depth 16");
    let filled = last_hashfull(&engine.read_until("bestmove "));
    assert!(filled > 0, "a depth 16 search left the table reading empty");
    engine.send("setoption name Clear Hash");
    engine.send("position startpos");
    engine.send("go depth 1");
    let emptied = first_hashfull(&engine.read_until("bestmove "));
    assert!(
        emptied < filled,
        "Clear Hash left hashfull at {emptied} after {filled}"
    );
    engine.quit();
}

/// A size set over UCI is the table the next search fills, so the same search fills one mebibyte
/// further than sixty-four.
#[test]
fn a_hash_size_set_over_uci_sizes_the_table_searched() {
    let filled = |mb: u32| -> u32 {
        let mut engine = Engine::spawn();
        engine.send(&format!("setoption name Hash value {mb}"));
        engine.sync();
        engine.send("position startpos");
        engine.send("go depth 12");
        let lines = engine.read_until("bestmove ");
        engine.quit();
        lines
            .iter()
            .filter(|l| l.starts_with("info depth "))
            .rev()
            .find_map(|l| field(l, "hashfull"))
            .expect("an info line with hashfull")
    };
    let (small, large) = (filled(1), filled(64));
    assert!(
        small > large,
        "hashfull {small} at 1 MB and {large} at 64 MB after the same search"
    );
}

/// The node limit is taken from the clocked run, so the two cost the same and differ only in the
/// limit.
#[test]
fn a_clocked_search_names_its_root_move_and_a_node_limited_one_stays_silent() {
    let watched = cadence_engine::search::CURRMOVE_AFTER_MS * 2;
    // Sized against the handcrafted evaluation: with the net a slow debug build can end its last
    // iteration before the root moves are named, its next one predicted not to fit.
    let (elapsed, clocked) = Engine::go_within(
        &["setoption name Use NNUE value false", "position startpos"],
        &format!("go movetime {watched}"),
        std::time::Duration::from_secs(60),
    );
    // Written down a live pipe while the clock runs, which `bench` cannot see: a search that
    // overshoots its movetime writing them loses games.
    assert!(
        elapsed < std::time::Duration::from_millis(watched * 2),
        "a {watched} ms search took {elapsed:?} while naming its root moves"
    );
    let named: Vec<&String> = clocked
        .iter()
        .filter(|l| l.starts_with("info currmove "))
        .collect();
    assert!(
        !named.is_empty(),
        "a {watched} ms search named no root move: {clocked:?}"
    );

    let board = Board::from_fen(START_FEN).expect("the start position");
    let legal = generate_legal(&board);
    let mut numbers = Vec::new();
    for line in &named {
        let toks: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(
            toks.len(),
            5,
            "a currmove line is `info currmove <move> currmovenumber <n>`: {line}"
        );
        assert_eq!(toks[3], "currmovenumber", "{line}");
        assert!(
            parse_uci(&legal, toks[2]).is_some(),
            "`{}` is not a legal move at the root: {line}",
            toks[2]
        );
        let number: usize = toks[4].parse().unwrap_or_else(|_| panic!("{line}"));
        assert!(
            (1..=legal.len()).contains(&number),
            "currmovenumber {number} is outside the {} root moves: {line}",
            legal.len()
        );
        numbers.push(number);
    }
    // A place in the root list: it climbs, and may fall only to the next iteration's first.
    for pair in numbers.windows(2) {
        assert!(
            pair[1] > pair[0] || pair[1] == 1,
            "currmovenumber went {} then {}: {numbers:?}",
            pair[0],
            pair[1]
        );
    }

    let nodes: u64 = clocked
        .iter()
        .rfind(|l| l.starts_with("info depth "))
        .and_then(|l| field(l, "nodes"))
        .expect("a completed iteration");
    let (_, counted) = Engine::go_within(
        &["setoption name Use NNUE value false", "position startpos"],
        &format!("go nodes {nodes}"),
        std::time::Duration::from_secs(60),
    );
    assert!(
        !counted.iter().any(|l| l.contains("currmove")),
        "a node-limited search of {nodes} nodes named a root move: {counted:?}"
    );
}

/// A mate maps outside the centipawn range, worth more than any score of the same sign.
fn score_key(line: &str) -> i64 {
    let toks: Vec<&str> = line.split_whitespace().collect();
    let at = toks
        .iter()
        .position(|t| *t == "score")
        .unwrap_or_else(|| panic!("no score on {line}"));
    let kind = toks.get(at + 1).unwrap_or_else(|| panic!("{line}"));
    let value: i64 = toks
        .get(at + 2)
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| panic!("{line}"));
    match *kind {
        "cp" => value,
        "mate" if value > 0 => 1_000_000 - value,
        "mate" => -1_000_000 - value,
        other => panic!("score kind `{other}` on {line}"),
    }
}

/// The maximum is `MAX_MOVES`, since a root asked for more lines reports the moves it has.
#[test]
fn uci_advertises_multipv() {
    let out = talk("uci\nquit\n");
    let expected = format!(
        "option name MultiPV type spin default 1 min 1 max {}",
        cadence_core::MAX_MOVES
    );
    assert!(
        out.lines().any(|l| l == expected),
        "no `{expected}` line in {out:?}"
    );
}

/// The default is what every rating list and SPRT plays, so a line that moves here is a defect. A
/// single line carries no `multipv` field.
#[test]
fn multipv_one_emits_exactly_what_the_option_never_set_emits() {
    let untouched = Engine::go(&["position startpos"], "go depth 10");
    let asked = Engine::go(
        &["setoption name MultiPV value 1", "position startpos"],
        "go depth 10",
    );
    let a = iteration_lines(&untouched);
    let b = iteration_lines(&asked);
    assert_eq!(a.len(), 10, "{untouched:?}");
    assert_eq!(a, b, "MultiPV 1 moved the iteration lines");
    for line in a.iter().chain(&b) {
        assert!(
            !line.contains(" multipv "),
            "a single line was numbered: {line}"
        );
    }
}

/// Numbered from one and restarting each iteration, which a GUI reads to keep the panel in place;
/// every line is legal to its end, and the move played is the first line's.
#[test]
fn multipv_above_one_reports_distinct_legal_moves_in_descending_order() {
    let wanted = 4;
    let out = Engine::go(
        &[
            &format!("setoption name MultiPV value {wanted}"),
            "position startpos",
        ],
        "go depth 8",
    );
    let board = Board::from_fen(START_FEN).expect("the start position");
    let legal = generate_legal(&board);
    let lines = iteration_lines(&out);
    assert_eq!(lines.len(), 8 * wanted, "{out:?}");
    for iteration in lines.chunks(wanted) {
        let mut moves = Vec::new();
        let mut scores = Vec::new();
        for (i, line) in iteration.iter().enumerate() {
            let number: usize =
                field(line, "multipv").unwrap_or_else(|| panic!("no multipv on {line}"));
            assert_eq!(number, i + 1, "the lines are numbered out of order: {line}");
            let toks: Vec<&str> = line.split_whitespace().collect();
            let at = toks
                .iter()
                .position(|t| *t == "pv")
                .unwrap_or_else(|| panic!("no pv on {line}"));
            let first = toks
                .get(at + 1)
                .unwrap_or_else(|| panic!("empty pv: {line}"));
            assert!(
                parse_uci(&legal, first).is_some(),
                "`{first}` is not a legal move at the root: {line}"
            );
            moves.push((*first).to_string());
            scores.push(score_key(line));
        }
        let mut distinct = moves.clone();
        distinct.sort();
        distinct.dedup();
        assert_eq!(
            distinct.len(),
            moves.len(),
            "a move was reported twice: {moves:?}"
        );
        for pair in scores.windows(2) {
            assert!(
                pair[0] >= pair[1],
                "the lines are not in descending order: {scores:?}"
            );
        }
        for line in iteration {
            let mut b = Board::from_fen(START_FEN).expect("the start position");
            let at = line
                .find(" pv ")
                .unwrap_or_else(|| panic!("no pv on {line}"));
            for mv in line[at + 4..].split_whitespace() {
                let m = parse_uci(&generate_legal(&b), mv)
                    .unwrap_or_else(|| panic!("`{mv}` is not legal where it is played: {line}"));
                b.play(m);
            }
        }
    }
    let last = &lines[lines.len() - wanted];
    let first = field::<String>(last, "pv").expect("a first move");
    assert_eq!(bestmove(&out.join("\n")), first, "{out:?}");
}

/// A second root move is a second search, so the count has to rise, or the option is accepted and
/// ignored.
#[test]
fn multipv_is_bounded_by_the_root_moves_and_costs_nodes_above_one() {
    let board = Board::from_fen(START_FEN).expect("the start position");
    let roots = generate_legal(&board).len();
    let out = Engine::go(
        &[
            &format!("setoption name MultiPV value {}", roots + 5),
            "position startpos",
        ],
        "go depth 5",
    );
    let lines = iteration_lines(&out);
    assert_eq!(lines.len(), 5 * roots, "{out:?}");

    let nodes = |setup: &[&str]| -> u64 {
        let out = Engine::go(setup, "go depth 8");
        out.iter()
            .rfind(|l| l.starts_with("info depth "))
            .and_then(|l| field(l, "nodes"))
            .expect("a completed iteration")
    };
    let one = nodes(&["setoption name MultiPV value 1", "position startpos"]);
    let four = nodes(&["setoption name MultiPV value 4", "position startpos"]);
    assert!(
        four > one,
        "MultiPV 4 searched {four} nodes against MultiPV 1's {one}"
    );
}
