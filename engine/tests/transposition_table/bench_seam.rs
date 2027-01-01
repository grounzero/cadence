// SPDX-License-Identifier: GPL-3.0-or-later

//! The bench's count depends on the code alone only if nothing stored for one position reaches the
//! next. Also here are the stored results that the fifty-move rule or a repetition makes untrue.

use cadence_core::{Move, generate_legal};
use cadence_engine::bench;
use cadence_engine::transposition_table::{self, Bound, Table};

use super::{bench_position, one_bucket, search_with, table};
use crate::support;

/// Shallow enough that a table of `bench::HASH_MB` holds a whole run. `bench::DEPTH` would not do,
/// because it changes.
const SEAM_DEPTH: u32 = 9;

/// Each position must cost what it costs alone. The second half shows that a table left uncleared
/// really does change the count, so the first half can fail.
/// The correction history's tests leave it to this one that a search repeats itself exactly.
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

    // Four times cheaper and not just cheaper, because with a table too small for the whole run the
    // second pass comes out a little higher or lower by chance.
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

/// The size is compiled in and not passed, so the summary line is where a reader learns it.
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

/// The key does not hold the fifty-move counter, so a score stored early in the count may be untrue
/// late in it. At a counter of 98 a used table must therefore score as an empty one does.
#[test]
fn a_table_cutoff_is_refused_late_in_the_fifty_move_window() {
    let early = "7k/8/8/8/8/8/8/KQ6 w - - 0 1";
    let late = "7k/8/8/8/8/8/8/KQ6 w - - 98 1";
    let warm = table(transposition_table::DEFAULT_HASH_MB);
    let _ = search_with(&mut support::position(early), 2, &warm);
    let (_, on_warm, _) = search_with(&mut support::position(late), 2, &warm);
    let empty = table(transposition_table::DEFAULT_HASH_MB);
    let (_, on_empty, _) = search_with(&mut support::position(late), 2, &empty);
    assert_eq!(
        on_warm, on_empty,
        "at a clock of 98 the warm table scored {on_warm} and an empty one {on_empty}"
    );
}

/// The other way round: a score that the coming draw cut short must not be used where the counter
/// is at 0.
#[test]
fn a_score_cut_short_by_the_fifty_move_rule_is_not_reused_early_in_the_window() {
    let early = "7k/8/8/8/8/8/8/KQ6 w - - 0 1";
    let late = "7k/8/8/8/8/8/8/KQ6 w - - 98 1";
    let warm = table(transposition_table::DEFAULT_HASH_MB);
    let _ = search_with(&mut support::position(late), 2, &warm);
    let (_, on_warm, _) = search_with(&mut support::position(early), 2, &warm);
    let empty = table(transposition_table::DEFAULT_HASH_MB);
    let (_, on_empty, _) = search_with(&mut support::position(early), 2, &empty);
    assert_eq!(
        on_warm, on_empty,
        "at a clock of 0 the table warmed at 98 scored {on_warm} and an empty one {on_empty}"
    );
}

/// Ends at White's 50th move, where Qf3+ allows ...Ke7 and that position stands for the third time.
/// After 94 of these plies it is White's 48th move, where the same check would bring that position
/// up for only the second time.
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

/// The first search stores an exact score for the position after Qf3+. Two moves later one reply
/// there completes a threefold repetition, so the position is worth a draw whatever was stored.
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

/// Where one side gives check with every move, a line can run to twice its depth, and a quiet reply
/// to check in the quiescence search adds one more half-move. The search allows for that much in
/// every position, so at a count of 89 a result stored at depth 5 is taken to reach 100 and must be
/// refused, and one at depth 4 is taken to reach 98 and is used.
#[test]
fn a_deep_result_is_refused_where_its_depth_reaches_the_fifty_move_draw() {
    let late = "7k/8/8/8/8/8/8/KQ6 w - - 88 1";
    let planted = |depth: Option<u8>| {
        let t = table(transposition_table::DEFAULT_HASH_MB);
        let mut b = support::position(late);
        if let Some(depth) = depth {
            for m in generate_legal(&b).iter() {
                b.make_move(m);
                t.store(b.key(), Move::NULL, 0, depth, Bound::Exact);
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

/// A depth-0 result is a quiescence bound or a move alone, so a deeper result for the same position
/// is worth more, even where the new bound is exact.
#[test]
fn a_depth_zero_store_keeps_a_deeper_result_for_the_same_position() {
    let t = one_bucket();
    t.new_search();
    let key = 0x0BAD_C0DE_0BAD_C0DE;
    t.store(key, Move::NULL, 100, 8, Bound::Exact);
    t.store(key, Move::NULL, 300, 0, Bound::Exact);
    let hit = t.probe(key).expect("still there");
    assert_eq!(
        (hit.depth, hit.score.to_bits()),
        (8, 100),
        "the depth-0 store replaced depth 8"
    );
}

#[test]
fn a_depth_zero_store_takes_no_slot_from_a_deep_bucket() {
    let t = one_bucket();
    t.new_search();
    let keys: Vec<u64> = (1..=4).map(|i| i * 0x0123_4567_89AB_CDEF).collect();
    for &key in &keys {
        t.store(key, Move::NULL, 10, 20, Bound::Exact);
    }
    t.store(0xAAAA_BBBB_CCCC_DDDD, Move::NULL, 10, 0, Bound::Exact);
    let deep = keys.iter().filter(|&&k| t.probe(k).is_some()).count();
    assert_eq!(deep, 4, "a depth-0 store left {deep} of 4 deep results");
}
