// SPDX-License-Identifier: GPL-3.0-or-later

//! The bench count shows a change in the search only if it depends on the code alone, so these
//! tests hold it the same in every run and every process. A change that moves it must also update
//! the count files at the repository root.

mod support;

use cadence_core::position::Board;
use cadence_core::{Colour, generate_legal};
use cadence_engine::bench::{self, DEPTH, POSITIONS, Report};
use cadence_engine::search::Limits;
use cadence_engine::time::budget;
use cadence_engine::tune::{PARAMS, Tunable, Tunables};
use std::ops::Range;
use std::sync::LazyLock;

/// Each search is slow, so the tests that read only its counts share one run.
static BENCH: LazyLock<Report> = LazyLock::new(bench::bench);
static HANDCRAFTED: LazyLock<Report> = LazyLock::new(bench::handcrafted);

fn positions() -> Vec<String> {
    POSITIONS
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

fn is_dfrc(board: &Board) -> bool {
    let layout = board.layout();
    for c in Colour::ALL {
        if board.castling_rights().any(c)
            && let Some(k) = layout.king_from[c.index()].get()
            && k.file() != cadence_core::types::File::E
        {
            return true;
        }
    }
    layout.rook_from.iter().any(|r| {
        r.get().is_some_and(|sq| {
            sq.file() != cadence_core::types::File::A && sq.file() != cadence_core::types::File::H
        })
    })
}

#[test]
fn the_position_list_is_checked_in_and_covers_the_game() {
    let fens = positions();
    assert!(fens.len() >= 24, "only {} positions", fens.len());
    // `DEPTH` is a constant, so without `black_box` clippy could decide this comparison at compile
    // time and reject it.
    let depth = std::hint::black_box(DEPTH);
    assert!(depth >= 3, "depth {depth}");
    let mut dfrc = 0;
    let mut black = 0;
    let mut rights = 0;
    let mut endings = 0;
    let mut in_check = 0;
    for fen in &fens {
        let b = Board::from_fen(fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
        // No game can reach such a position, but the engine would search it without complaint, so
        // it is caught here.
        assert!(
            !b.opponent_in_check(),
            "{fen}: the side not to move is in check"
        );
        assert!(!generate_legal(&b).is_empty(), "{fen}: no legal move");
        if is_dfrc(&b) {
            dfrc += 1;
        }
        if b.side_to_move() == Colour::Black {
            black += 1;
        }
        if b.castling_rights() != cadence_core::CastlingRights::NONE {
            rights += 1;
        }
        if cadence_engine::eval::phase(&b) <= 6 {
            endings += 1;
        }
        if b.in_check() {
            in_check += 1;
        }
    }
    // A repeated position would add time and detect nothing new.
    let mut sorted = fens.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), fens.len(), "duplicate positions");
    println!(
        "{} positions: {dfrc} DFRC, {black} Black to move, {rights} with rights, {endings} endings, {in_check} in check",
        fens.len()
    );
    assert!(dfrc >= 6, "only {dfrc} DFRC positions");
    assert!(black >= 6, "only {black} with Black to move");
    assert!(rights >= 8, "only {rights} with castling rights");
    assert!(endings >= 4, "only {endings} endings");
    assert!(in_check >= 1, "no position in check");
}

#[test]
fn the_bench_runs_under_no_time_budget() {
    // With no budget the clock decides nothing, so the count cannot depend on how fast the machine
    // is.
    assert_eq!(budget(&Limits::depth(DEPTH), Colour::White), None);
    assert_eq!(budget(&Limits::depth(DEPTH), Colour::Black), None);
}

#[test]
fn two_runs_in_one_process_agree_to_the_node_in_every_position() {
    let a = bench::bench();
    let b = bench::bench();
    assert!(a.nodes > 100_000, "{} nodes is not a bench", a.nodes);
    assert_eq!(a.lines.len(), positions().len());
    assert_eq!(a.nodes, a.lines.iter().map(|l| l.nodes).sum::<u64>());
    for (x, y) in a.lines.iter().zip(&b.lines) {
        assert_eq!(x, y, "{}", x.fen);
    }
    assert_eq!(a.nodes, b.nodes);
}

/// CI and `OpenBench` read this line, so its format is checked as well as its numbers. Returns the
/// nodes, then the nodes per second.
fn last_line(out: &str) -> (u64, u64) {
    let line = out.lines().last().unwrap_or_else(|| panic!("empty output"));
    let toks: Vec<&str> = line.split_whitespace().collect();
    assert_eq!(
        toks.len(),
        4,
        "last line is not `<nodes> nodes <nps> nps`: {line:?}"
    );
    assert_eq!(toks[1], "nodes", "{line:?}");
    assert_eq!(toks[3], "nps", "{line:?}");
    (
        toks[0].parse().unwrap_or_else(|_| panic!("{line:?}")),
        toks[2].parse().unwrap_or_else(|_| panic!("{line:?}")),
    )
}

fn run_binary() -> String {
    let out = std::process::Command::new(support::binary())
        .arg("bench")
        .output()
        .expect("run cadence bench");
    assert!(out.status.success(), "exited with {:?}", out.status);
    String::from_utf8(out.stdout).expect("stdout is UTF-8")
}

#[test]
fn two_processes_agree_with_each_other_and_with_the_library() {
    let a = run_binary();
    let b = run_binary();
    let (na, _) = last_line(&a);
    let (nb, _) = last_line(&b);
    assert_eq!(na, nb, "two processes disagree:\n{a}\n{b}");
    assert!(na > 100_000, "{na} nodes is not a bench");
    // Each position has a line of its own, so that comparing the output of two runs shows which
    // position differs.
    let fens = positions();
    for fen in &fens {
        assert!(
            a.lines().any(|l| l.contains(fen.as_str())),
            "no line for {fen} in {a}"
        );
    }
    let lib = bench::bench();
    assert_eq!(na, lib.nodes, "the binary and the library disagree");
}

/// CI makes the same comparison, and the `commit-msg` hook holds a message's `Bench:` line to
/// `bench.txt`.
#[test]
fn the_count_equals_bench_txt() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../bench.txt");
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| {
        panic!("bench.txt is missing at the repository root ({e}); it ships with bench")
    });
    let expected: u64 = text
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("bench.txt holds {text:?}, not a count"));
    let got = BENCH.nodes;
    assert_eq!(
        got, expected,
        "bench is {got} nodes, bench.txt says {expected}: if the change is intended, update \
         bench.txt and put `Bench: {got}` in the commit message"
    );
}

/// Must change only when some other part of the search does, because with the singular question off
/// none of its code may affect the count.
const WITHOUT_THE_QUESTION: u64 = 7_576_696;

#[test]
fn the_net_with_the_question_off_counts_as_before_it() {
    let mut off = Tunables::DEFAULT;
    PARAMS[Tunable::SingularDepth as usize].set(&mut off, 0);
    let got = bench::under(off).nodes;
    assert_eq!(
        got, WITHOUT_THE_QUESTION,
        "with singular_depth 0 the net's bench is {got} nodes, not the {WITHOUT_THE_QUESTION} it \
         was before the question"
    );
}

/// The search with no net, which scores positions with the handcrafted evaluation. No command
/// prints its count, so only these tests notice a change to it.
#[test]
fn the_handcrafted_count_equals_handcrafted_bench_txt() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../handcrafted-bench.txt");
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| {
        panic!("handcrafted-bench.txt is missing at the repository root ({e})")
    });
    let expected: u64 = text
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("handcrafted-bench.txt holds {text:?}, not a count"));
    let got = HANDCRAFTED.nodes;
    assert_eq!(
        got, expected,
        "the handcrafted search took {got} nodes, handcrafted-bench.txt says {expected}: a change \
         that moves it updates the file in the same pull request and puts `Handcrafted: {got}` in \
         the commit message, as the bench is declared"
    );
}

/// Each group's name in the list, and how many positions it holds.
fn groups() -> Vec<(String, usize)> {
    let mut groups: Vec<(String, usize)> = Vec::new();
    for line in POSITIONS.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix("# --- ") {
            let name = header.trim_end_matches('-').trim();
            groups.push((name.to_string(), 0));
        } else if !line.is_empty() && !line.starts_with('#') {
            let group = groups
                .last_mut()
                .unwrap_or_else(|| panic!("{line}: a position above every group header"));
            group.1 += 1;
        }
    }
    groups
}

fn nodes_of(report: &Report, positions: Range<usize>) -> u64 {
    report.lines[positions].iter().map(|l| l.nodes).sum()
}

/// Must write a line exactly as `bench-groups.txt` holds it: a group's nodes in the bench, its
/// nodes in the handcrafted search, and its name.
fn counted_groups() -> Vec<String> {
    let mut lines = Vec::new();
    let mut first = 0;
    for (name, positions) in groups() {
        let held = first..first + positions;
        let shipped = nodes_of(&BENCH, held.clone());
        let handcrafted = nodes_of(&HANDCRAFTED, held);
        lines.push(format!("{shipped:>10} {handcrafted:>10}  {name}"));
        first += positions;
    }
    assert_eq!(first, BENCH.lines.len(), "the groups hold every position");
    lines
}

/// The counts by group show which kind of position a change to the search affected, which the total
/// cannot.
#[test]
fn each_groups_count_equals_bench_groups_txt() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../bench-groups.txt");
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("bench-groups.txt is missing at the repository root ({e})"));
    let declared: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
    let counted = counted_groups();
    let moved: Vec<&str> = counted
        .iter()
        .map(String::as_str)
        .filter(|line| !declared.contains(line))
        .collect();
    assert!(
        moved.is_empty() && declared.len() == counted.len(),
        "bench-groups.txt does not hold these lines: {moved:#?}\nA change that moves a group's \
         count changes that group's line and no other. Its lines as this build counts them:\n{}",
        counted.join("\n")
    );
}
