// SPDX-License-Identifier: GPL-3.0-or-later

//! The fifty-move guards against lines longer than their depth, the margins at the ninety-ninth
//! half-move, late-move pruning on the mate scale, the line a table hit leaves, the correction's
//! convergence and a losing capture's reduction, each asked of the search as it stands.

mod support;

use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use cadence_core::position::Board;
use cadence_core::{Move, generate_legal};
use cadence_engine::corrhist::CorrectionHistory;
use cadence_engine::picker;
use cadence_engine::score::{DRAW, INFINITE, MATE, MATE_IN_MAX_PLY, is_mate, Score};
use cadence_engine::search::{
    Limits, cut_node_reduction, history_reduction, lmp_count, move_history, pv_reduction,
    reduction,
};
use cadence_engine::tune::Tunables;
use support::{Rng, board, position, table};

/// A placement as the board field of a FEN, from (square, piece) pairs, square 0 being a1.
fn placement(pieces: &[(usize, char)]) -> String {
    let mut ranks = Vec::new();
    for rank in (0..8).rev() {
        let mut row = String::new();
        let mut empty = 0;
        for file in 0..8 {
            match pieces.iter().find(|(s, _)| *s == rank * 8 + file) {
                Some((_, p)) => {
                    if empty > 0 {
                        row.push_str(&empty.to_string());
                        empty = 0;
                    }
                    row.push(*p);
                }
                None => empty += 1,
            }
        }
        if empty > 0 {
            row.push_str(&empty.to_string());
        }
        ranks.push(row);
    }
    ranks.join("/")
}

/// One search of a node at ply one on the table given, with no tables of endings.
fn node(tt: &cadence_engine::tt::Table, fen: &str, depth: u32, alpha: Score, beta: Score) -> Score {
    let stop = AtomicBool::new(false);
    let mut search = support::search(Limits::depth(depth), &stop, tt);
    search.node_window(&mut position(fen), depth, 1, alpha, beta)
}

/// Mates a depth-ten search finds through check extensions, twelve plies or more away, stored at a
/// zero clock and read back at clock 89, where the fifty-move draw comes first; the guard allows
/// it, since 89 and ten is under a hundred.
#[test]
fn a_mate_past_the_fifty_move_draw_is_not_read_back_at_a_later_clock() {
    const DEPTH: u32 = 10;
    const LATE: u32 = 89;
    let mut rng = Rng::new(0x5f1f_7e5e);
    let started = Instant::now();
    let (mut asked, mut long, mut wrong) = (0, Vec::new(), Vec::new());
    let materials = ["RR", "Q", "R"];
    while asked < 600 && started.elapsed() < Duration::from_secs(15 * 60) {
        let white = materials[asked % materials.len()];
        let mut pieces: Vec<(usize, char)> = Vec::new();
        for p in ['K', 'k'].into_iter().chain(white.chars()) {
            let s = loop {
                let s = rng.below(64);
                if !pieces.iter().any(|(t, _)| *t == s) {
                    break s;
                }
            };
            pieces.push((s, p));
        }
        let (wk, bk) = (pieces[0].0, pieces[1].0);
        if (wk % 8).abs_diff(bk % 8) <= 1 && (wk / 8).abs_diff(bk / 8) <= 1 {
            continue;
        }
        let field = placement(&pieces);
        if Board::from_fen(&format!("{field} b - - 0 40")).is_ok_and(|b| b.in_check()) {
            continue;
        }
        let at = |c: u32| format!("{field} w - - {c} 40");
        if generate_legal(&board(&at(0))).is_empty() {
            continue;
        }
        asked += 1;
        let tt = table();
        let found = node(&tt, &at(0), DEPTH, 0, 1);
        if !(is_mate(found) && found > 0) {
            continue;
        }
        // The mate is delivered at ply `MATE - found`, the node being at ply one.
        let plies = MATE - found - 1;
        if plies < 12 {
            continue;
        }
        let alone = node(&table(), &at(LATE), DEPTH, 0, 1);
        let read = node(&tt, &at(LATE), DEPTH, 0, 1);
        long.push(format!("{field} w: mate {plies} plies away, at {LATE} alone {alone}, read {read}"));
        if is_mate(read) && !is_mate(alone) {
            wrong.push(format!("{field} w: mate {plies} plies away, read {read} at clock {LATE}, alone {alone}"));
        }
    }
    println!(
        "GUARD {asked} positions, {} mates twelve plies or more away at depth {DEPTH}, {} read back as mates the clock draws",
        long.len(),
        wrong.len()
    );
    for line in &long {
        println!("GUARD-LONG {line}");
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// White is a queen up at half-move 99 with no mate in one: every move reaches the hundredth and
/// draws. The open window scores it so; a null window just above the draw is asked to fail low.
#[test]
fn at_the_ninety_ninth_half_move_no_margin_or_stand_pat_claims_a_win() {
    let fen = "7k/8/8/8/8/3Q4/8/K7 w - - 99 60";
    let open = node(&table(), fen, 1, -INFINITE, INFINITE);
    assert_eq!(open, DRAW, "the open window");
    let mut wrong = Vec::new();
    for depth in 0..=4 {
        let got = node(&table(), fen, depth, DRAW, DRAW + 1);
        println!("NINETY-NINE depth {depth}: {got} in the window ({DRAW}, {})", DRAW + 1);
        if got > DRAW {
            wrong.push(format!("depth {depth}: {got}"));
        }
    }
    assert!(wrong.is_empty(), "a bound above the draw: {wrong:?}");
}

/// Positions where Black threatens mate and one quiet move of White's alone stops it, found by a
/// seeded search. On the mate scale the node asks whether White escapes, and the count gives up
/// quiet moves past it.
#[test]
fn late_move_pruning_does_not_give_up_the_only_defence_against_mate() {
    let cases = [
        ("8/2k5/8/8/5nq1/8/5PPP/1B1N2K1 w - - 0 1", "d1e3"),
        ("8/5N2/8/8/6r1/5q2/2k2PPP/4BRK1 w - - 0 1", "g2g3"),
        ("8/3N4/6r1/8/3N2q1/8/5PPP/3k2K1 w - - 0 1", "g2g3"),
        ("8/8/8/8/1B4q1/5b2/3B1PPP/3k2K1 w - - 0 1", "g2g3"),
        ("6k1/2N3q1/8/8/8/5b2/5PPP/5RK1 w - - 0 1", "g2g3"),
        ("3k4/8/8/7N/6n1/8/1q3PPP/1B4KR w - - 0 1", "b1c2"),
        ("8/8/8/2N4k/6q1/8/1B3PPP/3N2Kb w - - 0 1", "d1e3"),
        ("8/B7/2k5/6q1/8/7b/5PPP/2N3K1 w - - 0 1", "g1f1"),
        ("5N2/8/8/8/5qn1/1B6/5PPP/2k3KB w - - 0 1", "f2f3"),
        ("8/Bk6/q7/8/7B/8/5PPP/2r2NK1 w - - 0 1", "h2h3"),
        ("8/2N5/B7/1N6/6q1/5b2/3k1PPP/6K1 w - - 0 1", "g2g3"),
    ];
    let mut wrong = Vec::new();
    for (fen, defence) in cases {
        let b = board(fen);
        let mut list = generate_legal(&b);
        picker::sort_from(&b, &mut list, 0, [Move::NULL; 2], &picker::Tables::none());
        let at = list
            .iter()
            .position(|m| m.to_uci_chess960() == defence)
            .expect("the defence is legal");
        for depth in 1..=3 {
            let count = lmp_count(&Tunables::HCE, depth);
            let got = node(&table(), fen, depth, -MATE_IN_MAX_PLY, -MATE_IN_MAX_PLY + 1);
            println!(
                "LMP {fen} depth {depth}: {defence} sorts at {at} of {}, the handcrafted count is {count}, the node returned {got}",
                list.len()
            );
            if got <= -MATE_IN_MAX_PLY {
                wrong.push(format!("{fen} depth {depth}: {got}"));
            }
        }
    }
    assert!(wrong.is_empty(), "the node claimed White is mated: {wrong:#?}");
}

/// A second search of the same position on the same table, whose PV nodes now find exact entries.
#[test]
fn a_second_search_on_the_same_table_reports_its_line() {
    const DEPTH: u32 = 9;
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut lines = Vec::new();
    for _ in 0..2 {
        let mut search = support::search(Limits::depth(DEPTH), &stop, &tt);
        let best = search.run(&mut position(support::MIDDLEGAME), &mut Vec::<u8>::new());
        assert!(!best.is_null());
        lines.push(search.pv().len());
    }
    println!("PV lengths at depth {DEPTH}: first {}, second {}", lines[0], lines[1]);
    assert!(
        lines[1] * 2 >= lines[0],
        "the second search's line is {} moves against the first's {}",
        lines[1],
        lines[0]
    );
}

/// The search moves each table towards the error left after all three corrections; one persistent
/// error of a hundred, fed back as the search feeds it, is asked to be corrected in full.
#[test]
fn a_persistent_error_is_corrected_in_full() {
    let b = board(support::MIDDLEGAME);
    for (name, tunables) in [("default", &Tunables::DEFAULT), ("handcrafted", &Tunables::HCE)] {
        let mut t = CorrectionHistory::new();
        for _ in 0..20_000 {
            let left = 100 - t.correction_at(&b);
            t.update_at(tunables, &b, left, 10);
        }
        let read = t.correction_at(&b);
        println!("CORRECTION {name}: {read} of an error of 100");
        assert!(read >= 95, "{name}: {read} of an error of 100");
    }
}

/// A losing capture's base reduction is one ply at most; every term after it, as the late-move
/// search takes them, is asked to keep it there.
#[test]
fn a_losing_capture_is_reduced_by_one_ply_at_most() {
    let b = board(support::MIDDLEGAME);
    let capture = generate_legal(&b)
        .iter()
        .find(|m| m.is_capture())
        .expect("a capture");
    let mut worst = (0, String::new());
    for (name, tunables) in [("default", &Tunables::DEFAULT), ("handcrafted", &Tunables::HCE)] {
        for depth in 3..=20 {
            for index in 3..40 {
                let base = reduction(tunables, false, false, capture, true, [Move::NULL; 2], depth, index);
                assert!(base <= 1, "{name}: base {base}");
                for (pv, cut) in [(false, false), (false, true), (true, false)] {
                    let shifted = history_reduction(tunables, base, move_history(capture, 0));
                    let r = cut_node_reduction(pv_reduction(shifted, pv), cut);
                    if r > worst.0 {
                        worst = (r, format!("{name} depth {depth} index {index} pv {pv} cut {cut}"));
                    }
                }
            }
        }
    }
    println!("REDUCTION a losing capture's largest: {} plies, at {}", worst.0, worst.1);
    assert!(worst.0 <= 1, "{} plies at {}", worst.0, worst.1);
}
