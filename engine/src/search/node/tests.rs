// SPDX-License-Identifier: GPL-3.0-or-later

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_core::{MAX_PLY, Move, generate_legal, parse_uci};

use super::lookup::mate_window;
use crate::continuation_history;
use crate::correction_history::CorrectionKeys;
use crate::eval;
use crate::position::Position;
use crate::score::{self, INFINITE, MATE_IN_MAX_PLY, Score, mate_in, mated_in, points};
use crate::search::pruning::shifted;
use crate::search::{Play, Search, Settings, StoredInLoop};
// Calls are recorded only in debug builds, so the tests that read them exist only there too.
#[cfg(debug_assertions)]
use crate::search::{Call, Expected, Via};
use crate::transposition_table::{Bound, Hit, Table};

const MIDDLEGAME: &str = "2rq1rk1/pb2bppp/1pn1pn2/8/2BP4/2N1PN2/PPQ2PPP/2R2RK1 w - - 4 14";

/// Far above what either position is worth, so that no early exit ends the node and every child is
/// searched as its parent asked.
#[cfg(debug_assertions)]
const HIGH: Score = points(2_000);

#[cfg(debug_assertions)]
fn searcher<'a>(stop: &'a AtomicBool, tt: &'a Table) -> Search<'a> {
    let mut search = Search::new(stop, tt);
    search.trace_calls();
    search
}

#[cfg(debug_assertions)]
fn at(search: &Search<'_>, ply: usize) -> Vec<Call> {
    search
        .calls()
        .iter()
        .filter(|c| c.ply == ply)
        .copied()
        .collect()
}

/// Too shallow for any reduction, so every child is searched at full depth.
#[cfg(debug_assertions)]
#[test]
fn a_null_window_node_hands_its_children_the_other_kind() {
    let stop = AtomicBool::new(false);
    for (parent, child) in [
        (Expected::Cut, Expected::All),
        (Expected::All, Expected::Cut),
    ] {
        let tt = Table::new(1).expect("a one mebibyte table");
        let mut search = searcher(&stop, &tt);
        let mut board = Position::new(Board::from_fen(MIDDLEGAME).expect("the middlegame"));
        let _ = search.node_expected(&mut board, 2, 0, HIGH, score::above(HIGH), parent);
        assert_eq!(
            at(&search, 0).iter().map(|c| c.kind).collect::<Vec<_>>(),
            [parent]
        );
        let children = at(&search, 1);
        assert!(children.len() > 1, "under {parent:?}: too few children");
        for (i, c) in children.iter().enumerate() {
            let via = if i == 0 { Via::First } else { Via::Null };
            assert_eq!(c.asked, Some((parent, via)), "under {parent:?}, child {i}");
            assert_eq!(c.kind, child, "under {parent:?}, child {i}");
        }
    }
}

#[cfg(debug_assertions)]
fn late_move_alone(base: u32, alpha: Score, parent: Expected) -> Vec<Call> {
    let stop = AtomicBool::new(false);
    let root = Board::from_fen(MIDDLEGAME).expect("the middlegame");
    let m = parse_uci(&generate_legal(&root), "h2h3").expect("a legal move");
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    let mut board = Position::new(root);
    search.root_depth = 4;
    search.make(&mut board, 0, m);
    let pv = parent == Expected::Pv;
    let _ = search.late_move(&mut board, 4, base, 0, 0, alpha, pv, parent);
    at(&search, 1)
}

/// With a high alpha the reduced move never beats it, so nothing is searched again. With a low one
/// it always does, and is.
#[cfg(debug_assertions)]
#[test]
fn a_reduced_late_moves_child_is_a_cut_node_and_its_re_search_flips_the_parent() {
    use Expected::{All, Cut, Pv};
    // The reduction takes two plies off four. A cut parent takes one more, and a PV parent gives
    // one back.
    let cases = [
        (HIGH, Cut, vec![(Via::Reduced, Cut, 1)]),
        (HIGH, All, vec![(Via::Reduced, Cut, 2)]),
        (HIGH, Pv, vec![(Via::Reduced, Cut, 3)]),
        (
            -HIGH,
            Cut,
            vec![(Via::Reduced, Cut, 1), (Via::Null, All, 4)],
        ),
        (
            -HIGH,
            All,
            vec![(Via::Reduced, Cut, 2), (Via::Null, Cut, 4)],
        ),
    ];
    for (alpha, parent, expected) in cases {
        let read: Vec<(Via, Expected, u32)> = late_move_alone(2, alpha, parent)
            .iter()
            .map(|c| {
                let (from, via) = c.asked.expect("a derived kind");
                assert_eq!(from, parent, "alpha {alpha}, {parent:?}");
                (via, c.kind, c.depth)
            })
            .collect();
        assert_eq!(read, expected, "alpha {alpha}, {parent:?}");
    }
}

#[cfg(debug_assertions)]
#[test]
fn an_unreduced_late_move_is_searched_once_at_full_depth() {
    use Expected::{All, Cut, Pv};
    for (alpha, parent, child) in [
        (HIGH, Cut, All),
        (HIGH, All, Cut),
        (HIGH, Pv, Cut),
        (-HIGH, Cut, All),
        (-HIGH, All, Cut),
    ] {
        let read: Vec<_> = late_move_alone(0, alpha, parent)
            .iter()
            .map(|c| (c.asked, c.kind, c.depth))
            .collect();
        assert_eq!(
            read,
            [(Some((parent, Via::Null)), child, 4)],
            "alpha {alpha}, {parent:?}"
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn the_null_moves_child_is_an_all_node() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = searcher(&stop, &tt);
    let root = Board::from_fen(MIDDLEGAME).expect("the middlegame");
    let m = parse_uci(&generate_legal(&root), "h2h3").expect("a legal move");
    let mut board = Position::new(root);
    search.root_depth = DEPTH;
    search.make(&mut board, 0, m);
    search.heuristics.evals[1] = Some(score::raised_by(BETA, 200));
    let _ = search.null_move(&mut board, DEPTH, 1, score::below(BETA), BETA, false);
    assert!(
        search.stats.null_attempts.get() > 0,
        "the null move was refused"
    );
    let read: Vec<_> = at(&search, 2).iter().map(|c| (c.asked, c.kind)).collect();
    assert_eq!(read, [(None, Expected::All)]);
}

/// A pawn can take a queen for nothing, so the capture beats any target and the reduced search must
/// run.
#[cfg(debug_assertions)]
#[test]
fn probcuts_child_flips_the_parent() {
    const HANGING: &str = "4k3/8/8/3q4/4P3/8/8/4K3 w - - 0 1";
    let stop = AtomicBool::new(false);
    for (parent, child) in [
        (Expected::Cut, Expected::All),
        (Expected::All, Expected::Cut),
    ] {
        let tt = Table::new(1).expect("a one mebibyte table");
        let mut search = searcher(&stop, &tt);
        let root = Board::from_fen(HANGING).expect("the hanging queen");
        let static_eval = eval::evaluate(&root);
        let mut board = Position::new(root);
        search.root_depth = 6;
        search.heuristics.evals[0] = Some(static_eval);
        let beta = static_eval;
        let cut = search.probcut(&mut board, 6, 0, score::below(beta), beta, parent);
        assert!(cut.is_some(), "the capture did not cut");
        assert_eq!(search.stats.probcut_searches.get(), 1, "under {parent:?}");
        let read: Vec<_> = at(&search, 1).iter().map(|c| (c.asked, c.kind)).collect();
        assert_eq!(
            read,
            [(Some((parent, Via::Null)), child)],
            "under {parent:?}"
        );
    }
}

/// Chosen so that the nodes below the null move search quiet moves until one cuts, and so use the
/// history rows this test reads.
const DEPTH: u32 = 9;
const BETA: Score = points(300);

/// A verification searches the node's own position again, so it must doubt the evaluation as much
/// as the node did.
#[test]
fn a_node_with_a_move_left_out_has_the_same_doubt() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search: Search<'_> = Search::new(&stop, &tt);
    let root = Board::from_fen(MIDDLEGAME).expect("the middlegame");
    let (keys, us) = (CorrectionKeys::of(&root), root.side_to_move());
    let any = generate_legal(&root).as_slice()[0];
    let board = Position::new(root);
    for _ in 0..100 {
        let tunables = search.tunables;
        search
            .heuristics
            .corrhist
            .update(&tunables, &keys, us, 100, 64);
    }
    let half = search.heuristics.corrhist.correction(&keys, us) / 2;
    assert!(half > 0, "nothing was learned");
    let raw = search.corrected_eval(&board, 1, false, &keys, us, None);
    assert_eq!(search.doubt(1, &keys, us, raw), half);
    search.excluded[1] = any;
    let raw = search.corrected_eval(&board, 1, false, &keys, us, None);
    assert_eq!(raw, None);
    assert_eq!(search.doubt(1, &keys, us, raw), half);
}

#[test]
fn a_score_beside_a_tablebase_win_is_not_shifted_into_one() {
    let near = score::below(score::TB_WIN_IN_MAX_PLY);
    for (eval, by) in [(near, 128), (-near, -128)] {
        let moved = shifted(Some(eval), by).expect("an evaluation");
        assert!(!score::is_decisive(moved), "{eval} moved by {by}");
    }
}

/// An earlier node left a move recorded at ply 1. The null move there must hide it, while the
/// root's move two plies up stays visible.
#[test]
fn a_null_move_hides_the_frame_below_it_and_not_the_one_above() {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let mut search = Search::new(&stop, &tt);
    let root = Board::from_fen(MIDDLEGAME).expect("the middlegame");
    let m = parse_uci(&generate_legal(&root), "h2h3").expect("a legal move");
    let mut board = Position::new(root);
    search.root_depth = DEPTH;
    search.make(&mut board, 0, m);
    let root_frame = search.heuristics.frames[0].expect("the root move's frame");
    // Stands for Black's king moving to a1, which no move below the null move can be, so the test
    // can recognise it.
    let stale = 11 * 64;
    search.heuristics.frames[1] = Some(stale);
    search.heuristics.evals[1] = Some(score::raised_by(BETA, 200));
    let _ = search.null_move(&mut board, DEPTH, 1, score::below(BETA), BETA, false);

    // Nodes below try null moves of their own, but only once this one has been made.
    assert!(
        search.stats.null_attempts.get() > 0,
        "the null move was refused"
    );
    assert_eq!(
        continuation_history::context(&search.heuristics.frames, 2, 1),
        None,
        "one ply up"
    );
    assert_eq!(
        continuation_history::context(&search.heuristics.frames, 2, 2),
        Some(root_frame),
        "two plies up"
    );
    let written = |context| {
        search
            .heuristics
            .conthist
            .row(context)
            .iter()
            .any(|&v| v != 0)
    };
    assert!(
        !written(stale),
        "a node below the null move read its ply's old frame"
    );
    assert!(
        written(root_frame),
        "no node below the null move read the root's move"
    );
}

/// Any ply away from both ends will do. The limits here are `mated_in(3)` = -31,997 and
/// `mate_in(4)` = 31,996.
const PLY: usize = 3;

#[test]
fn a_full_window_is_narrowed_to_being_mated_here_and_mating_next() {
    assert_eq!(
        mate_window(1, -INFINITE, INFINITE),
        Ok((mated_in(1), mate_in(2)))
    );
    assert_eq!(
        mate_window(1, -INFINITE, INFINITE),
        Ok((points(-31_999), points(31_998)))
    );
    assert_eq!(
        mate_window(PLY, points(-100), points(100)),
        Ok((points(-100), points(100)))
    );
}

#[test]
fn a_beta_at_or_below_being_mated_here_is_answered_by_that_bound() {
    let worst = mated_in(PLY);
    assert_eq!(mate_window(PLY, -INFINITE, worst), Err(worst));
    assert_eq!(mate_window(PLY, -INFINITE, worst), Err(points(-31_997)));
    assert_eq!(mate_window(PLY, -INFINITE, score::below(worst)), Err(worst));
}

#[test]
fn an_alpha_at_or_above_mating_next_is_answered_by_that_bound() {
    let best = mate_in(PLY + 1);
    assert_eq!(mate_window(PLY, best, INFINITE), Err(best));
    assert_eq!(mate_window(PLY, best, INFINITE), Err(points(31_996)));
    assert_eq!(mate_window(PLY, score::above(best), INFINITE), Err(best));
}

/// A node's kind is read from the width of its window, so an open window must never become one
/// point wide.
#[test]
fn an_open_window_is_never_narrowed_to_one_point() {
    let (worst, best) = (mated_in(PLY), mate_in(PLY + 1));
    assert_eq!(
        mate_window(PLY, score::below(best), INFINITE),
        Ok((score::below(best), INFINITE))
    );
    assert_eq!(
        mate_window(PLY, -INFINITE, score::above(worst)),
        Ok((-INFINITE, score::above(worst)))
    );
    assert_eq!(
        mate_window(PLY, score::lowered_by(best, 2), INFINITE),
        Ok((score::lowered_by(best, 2), best))
    );
    assert_eq!(
        mate_window(PLY, score::lowered_by(best, 2), INFINITE),
        Ok((points(31_994), points(31_996)))
    );
    assert_eq!(
        mate_window(PLY, -INFINITE, score::raised_by(worst, 2)),
        Ok((worst, score::raised_by(worst, 2)))
    );
    assert_eq!(
        mate_window(PLY, -INFINITE, score::raised_by(worst, 2)),
        Ok((points(-31_997), points(-31_995)))
    );
}

/// A node at `MAX_PLY` returns before it looks at the table, so this is the deepest ply that
/// matters. A mate on the next ply is then right at the edge of the mate scores.
#[test]
fn the_deepest_ply_bounds_the_window_at_the_edge_of_the_mate_range() {
    let ply = MAX_PLY - 1;
    let (worst, best) = (score::below(-MATE_IN_MAX_PLY), MATE_IN_MAX_PLY);
    assert_eq!((worst, best), (points(-31_745), points(31_744)));
    assert_eq!((mated_in(ply), mate_in(ply + 1)), (worst, best));
    assert_eq!(mate_window(ply, -INFINITE, INFINITE), Ok((worst, best)));
    assert_eq!(mate_window(ply, -INFINITE, worst), Err(worst));
    assert_eq!(mate_window(ply, best, INFINITE), Err(best));
    assert_eq!(
        mate_window(ply, worst, score::above(worst)),
        Ok((worst, score::above(worst)))
    );
    assert_eq!(
        mate_window(ply, score::below(best), best),
        Ok((score::below(best), best))
    );
}

#[test]
fn a_null_window_is_answered_at_a_bound_and_unchanged_just_inside_it() {
    let (worst, best) = (mated_in(PLY), mate_in(PLY + 1));
    assert_eq!(mate_window(PLY, score::below(worst), worst), Err(worst));
    assert_eq!(mate_window(PLY, best, score::above(best)), Err(best));
    assert_eq!(
        mate_window(PLY, worst, score::above(worst)),
        Ok((worst, score::above(worst)))
    );
    assert_eq!(
        mate_window(PLY, score::below(best), best),
        Ok((score::below(best), best))
    );
}

/// A queen against a lone king, where there is nearly always another check to give.
/// `checks_from_ahead` keeps those checks from being extended, so the search stays small.
const QUEEN_ENDING: &str = "8/2k5/8/8/8/8/1Q6/K7 w - - 0 1";

/// The planted entry has depth 0, so that no probe can use its score and only its move is read.
fn planted_node<S: Settings>(
    settings: S,
    fen: &str,
    depth: u32,
    window: (Score, Score),
    planted: Move,
) -> (Score, Option<Hit>, u64) {
    let stop = AtomicBool::new(false);
    let tt = Table::new(1).expect("a one mebibyte table");
    let board = Board::from_fen(fen).expect("a fen");
    let key = board.key();
    tt.store(key, planted, 0, 0, Bound::Upper);
    let mut position = Position::new(board);
    let mut search = Search::with_settings(&stop, &tt, settings);
    let score = search.node_window(&mut position, depth, 0, window.0, window.1);
    (
        score,
        tt.probe(key),
        search.stats.stored_first_cutoffs.get(),
    )
}

/// Both ways of searching the table's move must give the same score, bound and stored entry,
/// whichever legal move is planted.
fn the_two_paths_agree(fen: &str, depth: u32, windows: &[(Score, Score)]) -> (usize, usize) {
    let board = Board::from_fen(fen).expect("a fen");
    let (mut compared, mut cut) = (0, 0);
    for planted in generate_legal(&board).iter() {
        for &window in windows {
            let (first, first_entry, cuts) = planted_node(Play, fen, depth, window, planted);
            let (looped, looped_entry, _) = planted_node(StoredInLoop, fen, depth, window, planted);
            let at = format!("{fen}: {planted:?} stored, depth {depth}, window {window:?}");
            assert_eq!(first, looped, "{at}: the value");
            assert_eq!(first_entry, looped_entry, "{at}: the entry");
            compared += 1;
            cut += usize::from(cuts > 0);
        }
    }
    (compared, cut)
}

/// Windows around the static evaluation, so that some planted moves cut and some do not.
fn windows(fen: &str) -> [(Score, Score); 4] {
    let e = eval::evaluate(&Board::from_fen(fen).expect("a fen"));
    [
        (-INFINITE, INFINITE),
        (score::lowered_by(e, 51), score::lowered_by(e, 50)),
        (score::below(e), e),
        (score::raised_by(e, 49), score::raised_by(e, 50)),
    ]
}

/// At depth 1 every child is a quiescence search, which reads no history. The later moves are then
/// ordered the same both ways, so the whole node must agree.
#[test]
fn the_stored_move_path_agrees_with_the_move_loop_at_depth_1() {
    for fen in [
        MIDDLEGAME,
        QUEEN_ENDING,
        "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
    ] {
        let (compared, cut) = the_two_paths_agree(fen, 1, &windows(fen));
        assert!(
            compared > 0 && cut > 0,
            "{fen}: {cut} of {compared} cut on the stored move"
        );
    }
}

/// At depth 2 the table's move leads to depth 1 nodes, which write no history that the side at the
/// root reads. The later moves are then still ordered the same both ways.
#[test]
fn the_stored_move_path_agrees_with_the_move_loop_at_depth_2() {
    for fen in [MIDDLEGAME, QUEEN_ENDING] {
        let (compared, cut) = the_two_paths_agree(fen, 2, &windows(fen));
        assert!(
            compared > cut && cut > 0,
            "{fen}: {cut} of {compared} cut on the stored move"
        );
    }
}

/// At depth 3 searching the table's move does change the history the later moves are ranked by. The
/// two ways agree only if both rank them after that search.
#[test]
fn the_stored_move_path_agrees_with_the_move_loop_at_depth_3() {
    for fen in [MIDDLEGAME, QUEEN_ENDING] {
        let (compared, cut) = the_two_paths_agree(fen, 3, &windows(fen));
        assert!(
            compared > cut && cut > 0,
            "{fen}: {cut} of {compared} cut on the stored move"
        );
    }
}

#[cfg(debug_assertions)]
mod singular;
