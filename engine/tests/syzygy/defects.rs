// SPDX-License-Identifier: GPL-3.0-or-later

//! A table's floor one under beta at a PV node, a table's win read back at another clock, and how
//! often real searches with the tables meet the first.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use cadence_core::generate_legal;
use cadence_core::position::Board;
use cadence_engine::score::{is_decisive, tb_win_in};
use cadence_engine::search::Limits;
use cadence_engine::syzygy::{Tables, Wdl};

use super::{fixtures, loaded};
use crate::support::{self, Rng, board, position, table};

/// White wins, and beta sits one above the table's floor at ply one, so alpha raised to the floor
/// leaves the open window a point wide. A debug build checks each child's kind against its window.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_floor_one_under_beta_leaves_a_pv_node_an_open_window() {
    let tables = loaded(&fixtures());
    let fen = "8/8/8/4k3/8/8/8/R3K3 w - - 0 1";
    assert_eq!(tables.probe_wdl(&board(fen)), Some(Wdl::Win));
    let floor = tb_win_in(1);
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut search = support::search(Limits::depth(3), &stop, &tt);
    search.set_tables(&tables, false);
    let searched = catch_unwind(AssertUnwindSafe(|| {
        search.node_window(&mut position(fen), 3, 1, 0, floor + 1)
    }));
    let value = searched.expect("a child of the PV node was searched with a window its kind refuses");
    println!("FLOOR value {value} floor {floor}");
    assert!(value >= floor, "{value} under the floor {floor}");
}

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

/// Whether the side not to move is in check, so the FEN is not a position.
fn mover_gives_check(board_field: &str, side: char) -> bool {
    let other = if side == 'w' { 'b' } else { 'w' };
    Board::from_fen(&format!("{board_field} {other} - - 0 40")).is_ok_and(|b| b.in_check())
}

/// The won KBNK placement, White to move, farthest from zeroing, with the bishop on c1 and the
/// knight on b1, and its distance in plies.
fn longest_win(tables: &Tables) -> (String, i32) {
    let mut best = (String::new(), 0);
    for wk in 0..64_usize {
        for bk in 0..64_usize {
            let (wf, wr, bf, br) = (wk % 8, wk / 8, bk % 8, bk / 8);
            if [1, 2].contains(&wk) || [1, 2].contains(&bk) || wk == bk {
                continue;
            }
            if wf.abs_diff(bf) <= 1 && wr.abs_diff(br) <= 1 {
                continue;
            }
            let field = placement(&[(wk, 'K'), (bk, 'k'), (2, 'B'), (1, 'N')]);
            if mover_gives_check(&field, 'w') {
                continue;
            }
            let b = board(&format!("{field} w - - 0 40"));
            if tables.probe_wdl(&b) != Some(Wdl::Win) {
                continue;
            }
            let dtz = tables.probe_dtz(&b).expect("a distance");
            if dtz > best.1 {
                best = (field, dtz);
            }
        }
    }
    best
}

/// The win the table gives at a zero clock, stored, then the same placement at a clock where the
/// fifty-move rule draws it before the next zeroing move: searched alone, and read from that table.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_table_win_stored_at_a_zero_clock_is_not_read_back_where_the_clock_draws_it() {
    let tables = loaded(&fixtures());
    let (field, dtz) = longest_win(&tables);
    let clock = (105 - dtz).clamp(1, 89);
    assert!(clock + dtz > 100, "{field}: {dtz} plies to zeroing");
    let at = |c: i32| format!("{field} w - - {c} 40");
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut first = support::search(Limits::depth(5), &stop, &tt);
    first.set_tables(&tables, false);
    let won = first.node_window(&mut position(&at(0)), 5, 1, 0, 1);
    assert!(won > 0 && is_decisive(won), "at clock 0: {won}");
    let alone_tt = table();
    let mut alone = support::search(Limits::depth(5), &stop, &alone_tt);
    alone.set_tables(&tables, false);
    let searched = alone.node_window(&mut position(&at(clock)), 5, 1, 0, 1);
    let mut again = support::search(Limits::depth(5), &stop, &tt);
    again.set_tables(&tables, false);
    let read = again.node_window(&mut position(&at(clock)), 5, 1, 0, 1);
    println!(
        "CLOCK {field} w, {dtz} plies to zeroing: clock 0 {won}; clock {clock} alone {searched}, after clock 0 {read}"
    );
    assert!(!is_decisive(searched), "searched alone at clock {clock}: {searched}");
    assert!(
        !is_decisive(read),
        "at clock {clock}, {dtz} plies from zeroing, the table answered {read}"
    );
}

/// An empty square, on ranks two to seven for a pawn.
fn free(rng: &mut Rng, pieces: &[(usize, char)], pawn: bool) -> usize {
    loop {
        let s = if pawn { 8 + rng.below(48) } else { rng.below(64) };
        if !pieces.iter().any(|(t, _)| *t == s) {
            return s;
        }
    }
}

/// What the panic hook caught, read after each search.
static CAUGHT: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Six-man positions from a fixed list of materials, placed by a seeded walk, searched with a full
/// five-man set; a search is counted where a debug build's check of a child's kind fails.
#[test]
#[ignore = "reads a full five-man set from CADENCE_SYZYGY_PATH"]
fn sweep_real_searches_for_a_pv_node_given_a_null_window() {
    let tables = loaded(&fixtures());
    assert!(tables.cardinality() >= 5, "a five-man set");
    let materials: [(&str, &str); 8] = [
        ("RP", "rp"),
        ("RB", "rn"),
        ("QP", "qp"),
        ("RN", "rp"),
        ("BP", "np"),
        ("RR", "rb"),
        ("QP", "rp"),
        ("RP", "bp"),
    ];
    let depth: u32 = std::env::var("SWEEP_DEPTH").map_or(9, |d| d.parse().expect("a depth"));
    let count: usize = std::env::var("SWEEP_COUNT").map_or(300, |n| n.parse().expect("a count"));
    let cap = Duration::from_secs(25 * 60);
    std::panic::set_hook(Box::new(|info| {
        CAUGHT.lock().unwrap().push(info.to_string());
    }));
    let mut rng = Rng::new(0x5eed_0f_7ab1e5);
    let started = Instant::now();
    let (mut searched, mut kind, mut other) = (0, Vec::new(), Vec::new());
    while searched < count && started.elapsed() < cap {
        let (white, black) = materials[rng.below(materials.len())];
        let mut pieces: Vec<(usize, char)> = Vec::new();
        for p in ['K', 'k'].into_iter().chain(white.chars()).chain(black.chars()) {
            let s = free(&mut rng, &pieces, p.eq_ignore_ascii_case(&'p'));
            pieces.push((s, p));
        }
        let (wk, bk) = (pieces[0].0, pieces[1].0);
        if (wk % 8).abs_diff(bk % 8) <= 1 && (wk / 8).abs_diff(bk / 8) <= 1 {
            continue;
        }
        let side = if rng.below(2) == 0 { 'w' } else { 'b' };
        let field = placement(&pieces);
        if mover_gives_check(&field, side) {
            continue;
        }
        let fen = format!("{field} {side} - - 0 40");
        let Ok(b) = Board::from_fen(&fen) else { continue };
        if generate_legal(&b).is_empty() || tables.covers(&b) {
            continue;
        }
        searched += 1;
        CAUGHT.lock().unwrap().clear();
        let stop = AtomicBool::new(false);
        let tt = table();
        let result = catch_unwind(AssertUnwindSafe(|| {
            let mut search = support::search(Limits::depth(depth), &stop, &tt);
            search.set_tables(&tables, false);
            search.run(&mut position(&fen), &mut Vec::<u8>::new());
        }));
        if result.is_err() {
            let text = CAUGHT.lock().unwrap().join(" | ").replace('\n', " ");
            if text.contains(": Pv") && text.contains("left: true") && text.contains("right: false") {
                kind.push(format!("{fen} :: {text}"));
            } else {
                other.push(format!("{fen} :: {text}"));
            }
        }
    }
    let _ = std::panic::take_hook();
    println!(
        "SWEEP depth {depth}: {searched} positions in {:.0} s, {} with a PV node given a null window, {} other panics",
        started.elapsed().as_secs_f64(),
        kind.len(),
        other.len()
    );
    for line in kind.iter().chain(other.iter()) {
        println!("SWEEP-HIT {line}");
    }
}
