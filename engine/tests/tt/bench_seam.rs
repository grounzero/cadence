// SPDX-License-Identifier: GPL-3.0-or-later

//! The bench seam.

use cadence_core::{Move, generate_legal};
use cadence_engine::bench;
use cadence_engine::score::points;
use cadence_engine::tt::{self, Bound, StoredScore, Table};

use super::{bench_position, one_bucket, search_with, table};
use crate::support;

/// Not `bench::DEPTH`, which moves: a 16 MB table holds the whole run to depth eleven and saturates
/// above it, so nine sits three plies clear.
const SEAM_DEPTH: u32 = 9;

/// Each position's count must equal its standalone cost; the second half shows an uncleared run
/// really moves, so the first is testing something.
#[test]
fn the_bench_clears_the_table_between_positions() {
    let report = bench::bench();
    let fens = bench::positions();
    assert_eq!(report.lines.len(), fens.len());
    for line in &report.lines {
        let (best, _, nodes) = search_with(
            &mut bench_position(&line.fen),
            bench::DEPTH,
            &table(bench::HASH_MB),
        );
        assert_eq!(
            nodes, line.nodes,
            "{}: the bench counted {} nodes, a standalone search {nodes}",
            line.fen, line.nodes
        );
        assert_eq!(best, line.best, "{}", line.fen);
    }

    // A factor rather than a direction: a table that no longer holds the run makes the second pass
    // wobble either way.
    let shared = table(bench::HASH_MB);
    let pass = |shared: &Table| -> u64 {
        fens.iter()
            .map(|fen| search_with(&mut support::position(fen), SEAM_DEPTH, shared).2)
            .sum()
    };
    let first = pass(&shared);
    let second = pass(&shared);
    assert!(
        second * 4 < first,
        "a second pass over the same table cost {second} against {first}, inside the \
         factor of four this gate needs to be discriminating at all"
    );
}

/// Compiled in, not passed, and the summary line says what it was.
#[test]
fn the_bench_records_the_table_size_it_ran_at() {
    const { assert!(bench::HASH_MB >= 1) };
    let out = std::process::Command::new(support::binary())
        .arg("bench")
        .output()
        .expect("run cadence bench");
    let out = String::from_utf8(out.stdout).expect("stdout is UTF-8");
    assert!(
        out.contains(&format!("hash {} MB", bench::HASH_MB)),
        "the summary does not name the table size: {out}"
    );
}

/// A cutoff written early in a fifty-move window is not trusted late in it, since the key does not
/// carry the clock: at a halfmove clock of 98 a warm table scores what an empty one does.
#[test]
fn a_table_cutoff_is_refused_late_in_the_fifty_move_window() {
    let early = "7k/8/8/8/8/8/8/KQ6 w - - 0 1";
    let late = "7k/8/8/8/8/8/8/KQ6 w - - 98 1";
    let warm = table(tt::DEFAULT_HASH_MB);
    let _ = search_with(&mut support::position(early), 2, &warm);
    let (_, on_warm, _) = search_with(&mut support::position(late), 2, &warm);
    let empty = table(tt::DEFAULT_HASH_MB);
    let (_, on_empty, _) = search_with(&mut support::position(late), 2, &empty);
    assert_eq!(
        on_warm, on_empty,
        "at a clock of 98 the warm table scored {on_warm} and an empty one {on_empty}"
    );
}

/// The other way round: a score the fifty-move draw cut short late in a window is not reused early
/// in one, so at a clock of 0 a table warmed at a clock of 98 scores what an empty one does.
#[test]
fn a_score_cut_short_by_the_fifty_move_rule_is_not_reused_early_in_the_window() {
    let early = "7k/8/8/8/8/8/8/KQ6 w - - 0 1";
    let late = "7k/8/8/8/8/8/8/KQ6 w - - 98 1";
    let warm = table(tt::DEFAULT_HASH_MB);
    let _ = search_with(&mut support::position(late), 2, &warm);
    let (_, on_warm, _) = search_with(&mut support::position(early), 2, &warm);
    let empty = table(tt::DEFAULT_HASH_MB);
    let (_, on_empty, _) = search_with(&mut support::position(early), 2, &empty);
    assert_eq!(
        on_warm, on_empty,
        "at a clock of 0 the table warmed at 98 scored {on_warm} and an empty one {on_empty}"
    );
}

/// A game's moves to White's 50th, where Qf3+ allows ...Ke7, the third time that position stands.
/// The 94th ply is White's 48th move, the same position with that one only once behind it.
const REPEATED_GAME: &str = concat!(
    "d2d4 g8f6 g1f3 e7e6 g2g3 b7b5 f1g2 d7d5 c1g5 b8d7 f3e5 d7e5 ",
    "d4e5 h7h6 g5f6 g7f6 e5f6 d8f6 c2c3 h6h5 h2h4 b5b4 e1g1 h8g8 ",
    "b1d2 c7c6 a1c1 c8d7 e2e4 b4c3 c1c3 a8b8 d1c1 f8b4 c3b3 g8g4 ",
    "f1e1 b8b5 e1e3 f6d8 d2f1 d5d4 e3f3 d8b8 f1d2 b8c7 d2c4 b4f8 ",
    "e4e5 b5c5 g2h3 g4g7 h3f1 d7c8 c1f4 g7g4 f4f6 c5c4 b3b8 g4g7 ",
    "b8c8 c7c8 f1c4 a7a5 f6f4 c8d7 f3b3 d7a7 f4f3 a7c7 c4a6 c7e5 ",
    "f3c6 e8e7 a6b5 e5d6 c6e8 e7f6 b3f3 f6e5 f3f7 g7f7 e8f7 d6e7 ",
    "f7h5 e5d6 h5f3 e7d8 f3f4 e6e5 f4f3 d6e7 f3b7 e7f6 b7f3 f6e7 ",
    "f3b7 e7f6",
);

/// The score `go` ends on, in centipawns.
fn last_score(lines: &[String]) -> i32 {
    let line = lines
        .iter()
        .rev()
        .find(|l| l.contains(" score cp "))
        .unwrap_or_else(|| panic!("no centipawn score in {lines:?}"));
    let after = line.split(" score cp ").nth(1).expect("a score");
    after
        .split_whitespace()
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("{line}"))
}

/// Qf3+ searched at White's 48th move leaves an exact score for the position after it. At the
/// 50th one reply completes a threefold, so the position is worth the draw whatever was stored.
#[test]
fn a_stored_score_is_not_reused_past_a_threefold_the_game_has_since_reached() {
    let plies: Vec<&str> = REPEATED_GAME.split_whitespace().collect();
    assert_eq!(plies.len(), 98);
    let mut e = support::Engine::spawn();
    e.send("uci");
    e.read_until("uciok");
    e.send(&format!(
        "position startpos moves {}",
        plies[..94].join(" ")
    ));
    e.send("go depth 4 searchmoves b7f3");
    let early = last_score(&e.read_until("bestmove "));
    e.send(&format!("position startpos moves {}", plies.join(" ")));
    e.send("go depth 4 searchmoves b7f3");
    let late = last_score(&e.read_until("bestmove "));
    e.quit();
    assert!(
        early > 300,
        "at the 48th move Qf3+ scored {early}, not a win"
    );
    assert_eq!(
        late, 0,
        "at the 50th move Qf3+ scored {late}, past the threefold it allows"
    );
}

/// Below a clock of 90 a result can still reach past the fifty-move draw, a line running up to twice
/// its depth and a ply. At a clock of 89 an exact draw planted at every child of the root is refused
/// at depth 5 and taken at depth 4.
#[test]
fn a_deep_result_is_refused_where_its_depth_reaches_the_fifty_move_draw() {
    let late = "7k/8/8/8/8/8/8/KQ6 w - - 88 1";
    let planted = |depth: Option<u8>| {
        let t = table(tt::DEFAULT_HASH_MB);
        let mut b = support::position(late);
        if let Some(depth) = depth {
            for m in generate_legal(&b).iter() {
                b.make_move(m);
                t.store(
                    b.key(),
                    Move::NULL,
                    StoredScore::at(points(0), 0),
                    depth,
                    Bound::Exact,
                );
                b.unmake_move(m);
            }
        }
        search_with(&mut b, 2, &t).1
    };
    let empty = planted(None);
    assert_eq!(
        planted(Some(5)),
        empty,
        "a depth-5 result at a clock of 89 reaches the draw and was taken"
    );
    assert_ne!(
        planted(Some(4)),
        empty,
        "a depth-4 result at a clock of 89 stops short of the draw and was not taken"
    );
}

/// A depth-0 store keeps only a move, so it gives way to a deeper result for the same position,
/// even when its bound is exact.
#[test]
fn a_depth_zero_store_keeps_a_deeper_result_for_the_same_position() {
    let t = one_bucket();
    t.new_search();
    let key = 0x0BAD_C0DE_0BAD_C0DE;
    t.store(
        key,
        Move::NULL,
        StoredScore::at(points(100), 0),
        8,
        Bound::Exact,
    );
    t.store(
        key,
        Move::NULL,
        StoredScore::at(points(300), 0),
        0,
        Bound::Exact,
    );
    let hit = t.probe(key).expect("still there");
    assert_eq!(
        (hit.depth, hit.stored().bits()),
        (8, 100),
        "the depth-0 store replaced depth 8"
    );
}

/// Nor does a depth-0 store take a slot from a bucket of current deep results.
#[test]
fn a_depth_zero_store_takes_no_slot_from_a_deep_bucket() {
    let t = one_bucket();
    t.new_search();
    let keys: Vec<u64> = (1..=4).map(|i| i * 0x0123_4567_89AB_CDEF).collect();
    for &key in &keys {
        t.store(
            key,
            Move::NULL,
            StoredScore::at(points(10), 0),
            20,
            Bound::Exact,
        );
    }
    t.store(
        0xAAAA_BBBB_CCCC_DDDD,
        Move::NULL,
        StoredScore::at(points(10), 0),
        0,
        Bound::Exact,
    );
    let deep = keys.iter().filter(|&&k| t.probe(k).is_some()).count();
    assert_eq!(deep, 4, "a depth-0 store left {deep} of 4 deep results");
}
