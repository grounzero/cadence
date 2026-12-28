// SPDX-License-Identifier: GPL-3.0-or-later

//! Perft counts the positions reached by every line of a given length, and the counts are compared
//! here with known ones. The depths are small because these tests are for the command line and not
//! for the move generator.

mod support;

use std::process::Command;

use support::{standard_fen, tsv};

fn perft(args: &[&str]) -> Vec<String> {
    let out = Command::new(support::binary())
        .arg("perft")
        .args(args)
        .output()
        .expect("run cadence perft");
    assert!(
        out.status.success(),
        "cadence perft {args:?} exited with {:?}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .expect("stdout is UTF-8")
        .lines()
        .map(str::to_string)
        .collect()
}

fn nodes_line(lines: &[String]) -> u64 {
    lines
        .iter()
        .find_map(|l| l.strip_prefix("nodes "))
        .unwrap_or_else(|| panic!("no `nodes` line in {lines:?}"))
        .parse()
        .expect("nodes is a number")
}

fn words(fen: &str) -> Vec<&str> {
    fen.split_whitespace().collect()
}

#[test]
fn standard_suite_to_depth_4_and_startpos_to_5() {
    for row in tsv("standard-perft") {
        let (name, depth, want) = (&row[0], &row[1], row[2].parse::<u64>().expect("nodes"));
        let d: u32 = depth.parse().expect("depth");
        let limit = if name == "startpos" { 5 } else { 4 };
        if d > limit {
            continue;
        }
        let fen = standard_fen(name);
        let mut args = words(&fen);
        args.push(depth);
        let got = nodes_line(&perft(&args));
        assert_eq!(got, want, "{name} d{depth}");
    }
}

#[test]
fn startpos_keyword_is_the_start_position() {
    let via_keyword = nodes_line(&perft(&["startpos", "4"]));
    let fen = standard_fen("startpos");
    let mut args = words(&fen);
    args.push("4");
    assert_eq!(via_keyword, nodes_line(&perft(&args)));
}

#[test]
fn dfrc_arrays_to_depth_4() {
    for row in tsv("dfrc-arrays") {
        let fen = &row[2];
        let want: u64 = row[6].parse().expect("d4 nodes");
        let mut args = words(fen);
        args.push("4");
        assert_eq!(nodes_line(&perft(&args)), want, "{}/{} d4", row[0], row[1]);
    }
}

#[test]
fn castling_legality_positions_to_depth_3() {
    for row in tsv("castling-legality") {
        let fen = &row[2];
        let want: u64 = row[5].parse().expect("d3 nodes");
        let mut args = words(fen);
        args.push("3");
        assert_eq!(nodes_line(&perft(&args)), want, "{fen}");
    }
}

/// The corpus writes castling as the king taking its own rook, while these standard positions print
/// it as a GUI does, so `standard` translates it.
#[test]
fn divide_matches_the_corpus_rows() {
    for (name, depth) in [("startpos", "1"), ("startpos", "2"), ("kiwipete", "1")] {
        let mut want: Vec<(String, u64)> = tsv("perft-divide")
            .into_iter()
            .filter(|r| r[0] == name && r[1] == depth)
            .map(|r| (standard(&r[2]), r[3].parse().expect("nodes")))
            .collect();
        want.sort();
        let mut args = vec!["--divide"];
        let fen = standard_fen(name);
        args.extend(words(&fen));
        args.push(depth);
        let lines = perft(&args);
        let got: Vec<(String, u64)> = lines
            .iter()
            .filter_map(|l| l.split_once(": "))
            .map(|(m, n)| (m.to_string(), n.parse().expect("nodes")))
            .collect();
        assert_eq!(got, want, "{name} d{depth} divide");
        assert_eq!(nodes_line(&lines), want.iter().map(|(_, n)| n).sum::<u64>());
    }
}

fn standard(mv: &str) -> String {
    match mv {
        "e1h1" => "e1g1",
        "e1a1" => "e1c1",
        "e8h8" => "e8g8",
        "e8a8" => "e8c8",
        other => other,
    }
    .to_string()
}

/// A GUI expects e1g1 for castling in a standard position. In Chess960 a move such as f1g1 could
/// mean castling or an ordinary king move, so there castling is written as the king taking its own
/// rook.
#[test]
fn divide_spells_castling_as_the_position_does() {
    let standard = divide_moves("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1");
    for (want, not) in [("e1g1", "e1h1"), ("e1c1", "e1a1")] {
        assert!(
            standard.iter().any(|m| m == want),
            "no {want} in {standard:?}"
        );
        assert!(!standard.iter().any(|m| m == not), "{not} in {standard:?}");
    }
    let chess960 = divide_moves("1r2k2r/8/8/8/8/8/8/1R2K2R w KQkq - 0 1");
    for (want, not) in [("e1h1", "e1g1"), ("e1b1", "e1c1")] {
        assert!(
            chess960.iter().any(|m| m == want),
            "no {want} in {chess960:?}"
        );
        assert!(!chess960.iter().any(|m| m == not), "{not} in {chess960:?}");
    }
}

fn divide_moves(fen: &str) -> Vec<String> {
    let mut args = vec!["--divide"];
    args.extend(words(fen));
    args.push("1");
    perft(&args)
        .iter()
        .filter_map(|l| l.split_once(": "))
        .map(|(m, _)| m.to_string())
        .collect()
}

/// 200 threads are more than there are moves at the root, so fewer are started than were asked for.
#[test]
fn thread_count_does_not_change_the_total() {
    let fen = standard_fen("kiwipete");
    let mut base = words(&fen);
    base.push("3");
    let one = nodes_line(&perft(&[&["--threads", "1"], base.as_slice()].concat()));
    let four = nodes_line(&perft(&[&["--threads", "4"], base.as_slice()].concat()));
    let many = nodes_line(&perft(&[&["--threads", "200"], base.as_slice()].concat()));
    let default = nodes_line(&perft(&base));
    assert!(
        one == four && four == many && many == default,
        "{one} {four} {many} {default}"
    );
    // Depth 0 counts the position itself, and depth 1 the 20 first moves.
    assert_eq!(nodes_line(&perft(&["startpos", "0"])), 1);
    assert_eq!(nodes_line(&perft(&["startpos", "1"])), 20);
}

#[test]
fn usage_errors_exit_2() {
    for args in [
        vec![],
        vec!["startpos"],
        vec!["startpos", "x"],
        vec!["--threads", "0", "startpos", "1"],
        vec!["not", "a", "fen", "1"],
        // A depth of 257 is past the limit. The position is mate, so the count would end at once if
        // the depth were not refused.
        vec!["7k/6Q1/6K1/8/8/8/8/8", "b", "-", "-", "0", "1", "257"],
    ] {
        let out = Command::new(support::binary())
            .arg("perft")
            .args(&args)
            .output()
            .expect("run cadence perft");
        assert_eq!(out.status.code(), Some(2), "cadence perft {args:?}");
        let err = String::from_utf8(out.stderr).expect("stderr is UTF-8");
        assert!(err.contains("cadence perft"), "{args:?}: {err}");
    }
}

/// No game reaches these positions, so there is no known count to compare with. The program must
/// still not crash, and the `--divide` counts must add up to the total.
#[test]
fn a_position_with_the_side_not_to_move_in_check_is_counted_not_fatal() {
    for fen in [
        "k7/8/8/8/8/8/8/R6K w - - 0 1",
        "4k3/8/8/8/8/8/8/4R2K w - - 0 1",
        "kK6/8/8/8/8/8/8/8 w - - 0 1",
    ] {
        for depth in ["1", "3"] {
            let mut args = words(fen);
            args.push(depth);
            let total = nodes_line(&perft(&args));
            assert!(total > 0, "{fen} at depth {depth}: no nodes");

            let mut divide_args = vec!["--divide"];
            divide_args.extend(words(fen));
            divide_args.push(depth);
            let lines = perft(&divide_args);
            let summed: u64 = lines
                .iter()
                .filter_map(|l| l.split_once(": "))
                .filter_map(|(_, n)| n.parse::<u64>().ok())
                .sum();
            assert_eq!(summed, total, "{fen} at depth {depth}: divide disagrees");
        }
    }
}
