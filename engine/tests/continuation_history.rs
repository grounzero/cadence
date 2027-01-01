// SPDX-License-Identifier: GPL-3.0-or-later

//! The continuation history scores a quiet move by which move was made one or two plies before it.
//! Each ordering test follows the whole chain, from the search writing a score to the move order
//! changing, because either half alone would pass on a table that does nothing.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_core::{Move, MoveList, generate_legal, parse_uci};
use cadence_engine::continuation_history::{self, ContinuationHistory, Frame, OFFSETS, PIECE_TO};
use cadence_engine::history::HISTORY_MAX;
use cadence_engine::picker::{Tables, sort_from};
use cadence_engine::search::{Limits, Search};
use cadence_engine::transposition_table::Table;
use support::{board, table};

/// Deep enough that the scores are well filled in before the last iteration orders its moves.
const ORDER_DEPTH: u32 = 6;

/// Deep enough that nodes give up quiet moves without searching them, whose scores must not be
/// lowered.
const DEBIT_GATE_DEPTH: u32 = 9;

// Quiet moves cause cutoffs again and again here, so the rows for the best line are filled.
use support::MIDDLEGAME;

fn searched<'a>(stop: &'a AtomicBool, tt: &'a Table) -> (Search<'a>, Vec<Move>) {
    let mut b = support::position(MIDDLEGAME);
    let mut s = support::search(Limits::depth(ORDER_DEPTH), stop, tt);
    let best = s.run(&mut b, &mut Vec::new());
    assert!(!best.is_null(), "no move");
    assert_eq!(s.completed_depth(), ORDER_DEPTH, "depth not completed");
    let pv = s.pv().to_vec();
    assert!(pv.len() >= 2, "a principal variation of {} moves", pv.len());
    (s, pv)
}

/// The first two checks stop the third from passing for the wrong reason: the search wrote the row,
/// and the row tells the quiet moves apart. Only then does a changed order show that the sort reads
/// it.
fn the_order_follows(b: &Board, row: &[i16], offset: usize) {
    let quiets: Vec<Move> = generate_legal(b).iter().filter(|m| !m.is_noisy()).collect();
    assert!(quiets.len() > 1, "offset {offset}: no quiet moves to rank");
    let scores: Vec<i16> = quiets
        .iter()
        .map(|&m| row[continuation_history::piece_to(b, m)])
        .collect();
    let high = *scores.iter().max().expect("a quiet move");
    let low = *scores.iter().min().expect("a quiet move");
    assert!(high > 0, "offset {offset}: no quiet move was ever credited");
    assert!(
        high > low,
        "offset {offset}: every quiet move scores {high}"
    );

    let mut continuation = [None; OFFSETS.len()];
    continuation[OFFSETS
        .iter()
        .position(|&o| o == offset)
        .expect("an offset")] = Some(row);
    let mut flat = generate_legal(b);
    let mut ranked = flat.clone();
    sort_from(b, &mut flat, 0, [Move::NULL; 2], &Tables::none());
    let view = Tables {
        butterfly: &[],
        continuation,
    };
    sort_from(b, &mut ranked, 0, [Move::NULL; 2], &view);
    let first_quiet = |l: &MoveList| l.iter().position(|m| !m.is_noisy()).expect("a quiet move");
    let cut = first_quiet(&flat);
    assert_eq!(cut, first_quiet(&ranked), "offset {offset}: a band moved");
    assert_eq!(
        flat.as_slice()[..cut],
        ranked.as_slice()[..cut],
        "offset {offset}: the noisy moves were reordered"
    );
    assert_ne!(
        flat.as_slice()[cut],
        ranked.as_slice()[cut],
        "offset {offset}: the row separates the quiet moves and the same one came first anyway"
    );
    assert_eq!(
        row[continuation_history::piece_to(b, ranked.as_slice()[cut])],
        high,
        "offset {offset}: the best-scoring quiet move is not first"
    );
}

#[test]
fn a_cutoff_writes_the_row_of_the_move_before_it_and_the_order_follows() {
    let (stop, tt) = (AtomicBool::new(false), table());
    let (s, pv) = searched(&stop, &tt);
    let mut b = board(MIDDLEGAME);
    let context = continuation_history::frame(&b, pv[0]).expect("a frame");
    b.make_move(pv[0]);
    the_order_follows(&b, s.continuation().row(context), 1);
}

#[test]
fn a_cutoff_writes_the_row_of_the_move_two_plies_up_and_the_order_follows() {
    let (stop, tt) = (AtomicBool::new(false), table());
    let (s, pv) = searched(&stop, &tt);
    let mut b = board(MIDDLEGAME);
    let context = continuation_history::frame(&b, pv[0]).expect("a frame");
    b.make_move(pv[0]);
    b.make_move(pv[1]);
    the_order_follows(&b, s.continuation().row(context), 2);
}

/// A null move moves no piece, so the node after it must find no move one ply back, and must still
/// find the one two plies back. The search at the end shows that real nodes do meet a missing move.
#[test]
fn a_null_move_leaves_its_ply_absent_and_the_ply_above_it_present() {
    let b = board(&support::standard_fen("kiwipete"));
    let m = generate_legal(&b).iter().next().expect("a move");
    let root = continuation_history::frame(&b, m);
    let frames: [Frame; 3] = [root, None, None];
    assert_eq!(
        continuation_history::context(&frames, 2, 1),
        None,
        "the null move's ply"
    );
    assert_eq!(
        continuation_history::context(&frames, 2, 2),
        root,
        "the move above it"
    );
    assert_eq!(
        continuation_history::context(&frames, 1, 2),
        None,
        "above the root"
    );
    assert_eq!(
        continuation_history::context(&frames, 0, 1),
        None,
        "the root"
    );

    let (stop, tt) = (AtomicBool::new(false), table());
    let (s, _) = searched(&stop, &tt);
    assert!(s.continuation_absent() > 0, "no node read an absent frame");
}

/// This shows only that the search does lower scores. The unit test beside `remember_history`
/// checks which moves it lowers, because these counters leave out the skipped moves before they
/// count.
#[test]
fn a_cutoff_debits_only_the_quiet_moves_its_node_searched_in_every_table() {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut s = support::search(Limits::depth(DEBIT_GATE_DEPTH), &stop, &tt);
    let mut b = support::position(&support::standard_fen("kiwipete"));
    s.run(&mut b, &mut Vec::new());
    assert!(
        s.continuation_debits() > 100,
        "only {} debits",
        s.continuation_debits()
    );
    assert!(s.continuation_credits() > 0, "no credits");
}

/// The transposition table is cleared between the runs, so a different node count means that
/// something the search learned carried over. The rows are compared too, because scores carried
/// over in this table need not change the tree.
#[test]
fn the_tables_do_not_survive_a_second_search() {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut b = support::position(&support::standard_fen("kiwipete"));
    let mut s = support::search(Limits::depth(ORDER_DEPTH), &stop, &tt);
    let rows = |s: &Search<'_>| -> Vec<i16> {
        (0..PIECE_TO)
            .flat_map(|c| s.continuation().row(c as u16).to_vec())
            .collect()
    };

    let _ = s.run(&mut b, &mut Vec::new());
    let nodes = s.nodes();
    let first = rows(&s);
    assert!(first.iter().any(|&v| v != 0), "the first run wrote nothing");

    tt.clear();
    let _ = s.run(&mut b, &mut Vec::new());
    assert_eq!(s.nodes(), nodes, "the second run searched a different tree");
    assert!(
        first == rows(&s),
        "the second run started from the first's table"
    );
}

/// Castling is stored as the king moving onto its own rook, so that destination must fit in the
/// table too.
#[test]
fn every_frame_indexes_inside_the_table() {
    let mut seen = 0;
    for fen in support::corpus_fens() {
        let b = board(&fen);
        for m in generate_legal(&b).iter() {
            let i = continuation_history::piece_to(&b, m);
            assert!(i < PIECE_TO, "{fen}: {m:?} indexes past the table");
            assert_eq!(
                continuation_history::frame(&b, m),
                Some(i as u16),
                "{fen}: {m:?}"
            );
            seen += 1;
        }
    }
    assert!(seen > 0, "the corpus produced no moves");
}

/// The index is the piece, numbered from White's pawn to Black's king, times 64, plus the
/// destination counted from a1. A promotion is indexed by its pawn, and castling by the king moving
/// onto its own rook.
#[test]
fn a_move_indexes_its_piece_and_its_destination() {
    let cases = [
        (
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
            "g1f3",
            85,
        ),
        (
            "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1",
            "g8f6",
            493,
        ),
        ("8/4P3/8/8/8/8/k7/4K3 w - - 0 1", "e7e8q", 60),
        ("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1", "e1h1", 327),
        ("r3k2r/8/8/8/8/8/8/R3K2R b KQkq - 0 1", "e8a8", 760),
        ("rk5r/8/8/8/8/8/8/RK5R w AHah - 0 1", "b1a1", 320),
    ];
    for (fen, uci, index) in cases {
        let b = board(fen);
        let m = parse_uci(&generate_legal(&b), uci).unwrap_or_else(|| panic!("{fen}: no {uci}"));
        assert_eq!(continuation_history::piece_to(&b, m), index, "{fen}: {uci}");
        let frame = continuation_history::frame(&b, m);
        assert_eq!(frame, Some(index as u16), "{fen}: {uci}");
    }
}

/// Writes the table's first and last scores, because a table that started in the wrong place would
/// lose one end of itself.
#[test]
fn the_table_starts_on_its_boundary_and_holds_both_its_ends() {
    let boundary = if cfg!(target_os = "linux") {
        2 << 20
    } else {
        64
    };
    let (first, last) = (0, PIECE_TO - 1);
    for _ in 0..3 {
        let mut table = ContinuationHistory::new();
        assert!(table.is_clear(), "a new table holds a score");
        assert_eq!(table.row(0).as_ptr().addr() % boundary, 0);
        for (end, bonus) in [(first, HISTORY_MAX / 2), (last, -HISTORY_MAX / 2)] {
            for _ in 0..2 {
                table.update(end as u16, end, bonus);
            }
            let score = i32::from(table.row(end as u16)[end]);
            assert_eq!(score, bonus * 3 / 2, "{bonus} given twice at {end}");
        }
        table.clear();
        assert!(table.is_clear(), "clearing left a score behind");
    }
}

#[test]
fn a_real_search_leaves_every_continuation_entry_inside_the_bound() {
    let (stop, tt) = (AtomicBool::new(false), table());
    let (s, _) = searched(&stop, &tt);
    for c in 0..PIECE_TO {
        for (i, &v) in s.continuation().row(c as u16).iter().enumerate() {
            assert!(
                i32::from(v).abs() <= HISTORY_MAX,
                "row {c} column {i}: {v} is outside the bound"
            );
        }
    }
}
