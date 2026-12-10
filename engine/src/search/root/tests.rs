// SPDX-License-Identifier: GPL-3.0-or-later

use std::sync::atomic::{AtomicBool, Ordering};

use cadence_core::position::Board;
use cadence_core::{Move, START_FEN, generate_legal, parse_uci, to_uci};

use crate::bench::positions;
use crate::position::Position;
use crate::score::{INFINITE, Score};
use crate::search::{Limits, RootLine, Search};
use crate::tt::Table;

/// Node limits that stop the bench positions' searches inside an iteration, after one completed.
const NODES: [u64; 4] = [2_000, 5_000, 12_000, 30_000];

/// The last `info depth` line's first `pv` move, and whether the line marks its score a lower
/// bound.
fn last_line(out: &[u8]) -> Option<(String, bool)> {
    let text = String::from_utf8_lossy(out);
    let line = text.lines().rev().find(|l| l.starts_with("info depth "))?;
    let first = line.split(" pv ").nth(1)?.split_whitespace().next()?;
    Some((first.to_string(), line.contains(" lowerbound ")))
}

/// A stop plays a later root move that beat the completed iteration's move in the iteration it cut
/// short, with that move's line, reported last as a lower bound; otherwise the completed
/// iteration's move. The score stays the completed iteration's either way.
#[test]
fn a_stop_plays_a_later_root_move_that_beat_the_first() {
    let tt = Table::new(16).expect("a table");
    let (mut later_played, mut wrong) = (0, Vec::new());
    for fen in positions() {
        for nodes in NODES {
            tt.clear();
            let stop = AtomicBool::new(false);
            let mut search = Search::new(&stop, &tt);
            search.set_limits(Limits {
                nodes: Some(nodes),
                ..Limits::default()
            });
            let mut board = Position::new(Board::from_fen(fen).expect("a bench position"));
            let mut out = Vec::new();
            let best = search.run(&mut board, &mut out);
            let Some(&(completed, score)) = search.run.roots.last() else {
                continue;
            };
            if !search.run.aborted {
                continue;
            }
            // The root's row holds the last move to raise alpha in the iteration the stop cut
            // short, which searched the completed iteration's move first.
            let row = search.table.line(0).to_vec();
            let later = row.first().is_some_and(|&m| m != completed);
            let want = if later { row[0] } else { completed };
            // A move the row does not name failed high in an earlier window, which the row forgot.
            let carried = best != want && best != completed;
            let reported = last_line(&out);
            let spelled = reported.as_ref().map(|(first, _)| first.clone());
            let marked = reported.is_some_and(|(_, bound)| bound);
            let named = spelled == Some(to_uci(best, &generate_legal(&board), false));
            let pv_held = !later || carried || search.pv() == row.as_slice();
            if later && best == completed
                || search.score() != score
                || !pv_held
                || !named
                || marked != (best != completed)
                || search.pv().first() != Some(&best)
            {
                wrong.push(format!(
                    "{fen}, {nodes} nodes: played {best:?} with pv {:?} and score {}, wanted \
                     {want:?} with score {score}; last line {spelled:?}, lower bound {marked}",
                    search.pv(),
                    search.score()
                ));
            }
            later_played += usize::from(later);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(
        later_played > 0,
        "no stop came after a later root move beat the first"
    );
}

/// A stop a ponderhit made where a fresh search would not have started the iteration it cut short
/// keeps the completed iteration's move whole, as does a search of more than one line.
#[test]
fn a_ponderhit_s_stop_and_a_second_line_keep_the_completed_iteration_s_move() {
    let tt = Table::new(1).expect("a table");
    let stop = AtomicBool::new(false);
    let mut board = Position::new(Board::from_fen(START_FEN).expect("the start"));
    let legal = generate_legal(&board);
    let (first, later) = (
        parse_uci(&legal, "e2e4").expect("legal"),
        parse_uci(&legal, "d2d4").expect("legal"),
    );
    for (refused, lines) in [(false, 1), (true, 1), (false, 2)] {
        let mut search = Search::new(&stop, &tt);
        search.set_lines(lines, None);
        search.run.completed_depth = 4;
        search.run.best = first;
        search.run.score = 30;
        search.run.pv = vec![first];
        search.run.improved = Some(RootLine {
            mv: later,
            score: 45,
            pv: vec![later],
        });
        search.run.refused_at_hit = refused;
        let mut out = Vec::new();
        search.play_kept(&mut board, &mut out);
        let played = !refused && lines == 1;
        let want = if played { later } else { first };
        assert_eq!(
            (search.run.best, search.run.score, search.run.pv.clone()),
            (want, 30, vec![want]),
            "refused {refused}, {lines} lines"
        );
        let reported = if played {
            Some(("d2d4".to_string(), true))
        } else {
            None
        };
        assert_eq!(
            last_line(&out),
            reported,
            "refused {refused}, {lines} lines"
        );
    }
}

/// White's queen stands attacked by two pawns: `a2a3` loses it and `d4a4` saves it with check.
const QUEEN_HANGS: &str = "rnbqkbnr/pp3ppp/8/2ppp3/3Q4/8/PPPPPPPP/RNB1KBNR w KQkq - 0 1";

/// Deep enough for the queen's loss to be seen, shallow enough to cost nothing.
const DEPTH: u32 = 4;

/// The root searched over `moves` in that order.
fn root(
    search: &mut Search<'_>,
    board: &mut Position,
    moves: &[Move],
    (lo, hi): (Score, Score),
) -> Score {
    let legal = generate_legal(board);
    let list = (&legal, moves);
    let mut out = Vec::new();
    search.search_root(board, list, DEPTH, &mut out, lo, hi).1
}

/// A later root move that failed high in a window under its score keeps its claim through the
/// wider re-search, so a stop that comes before the re-search settles anything plays it.
#[test]
fn a_stop_in_the_wider_re_search_plays_the_move_that_failed_high() {
    let tt = Table::new(16).expect("a table");
    let stop = AtomicBool::new(false);
    let mut board = Position::new(Board::from_fen(QUEEN_HANGS).expect("a position"));
    let legal = generate_legal(&board);
    let (first, later) = (
        parse_uci(&legal, "a2a3").expect("legal"),
        parse_uci(&legal, "d4a4").expect("legal"),
    );
    let mut search = Search::new(&stop, &tt);
    search.begin(&board);
    let full = (-INFINITE, INFINITE);
    let lost = root(&mut search, &mut board, &[first], full);
    let saved = root(&mut search, &mut board, &[later], full);
    assert!(saved - lost >= 300, "a2a3 scored {lost} and d4a4 {saved}");
    // A third of the gap inside each score, so the first fails low and the later one high.
    let (alpha, beta) = (lost + (saved - lost) / 3, saved - (saved - lost) / 3);
    let high = root(&mut search, &mut board, &[first, later], (alpha, beta));
    assert!(high >= beta, "d4a4 scored {high} in ({alpha}, {beta})");
    stop.store(true, Ordering::Relaxed);
    root(&mut search, &mut board, &[first, later], (alpha, INFINITE));
    assert!(search.run.aborted, "the re-search was not stopped");
    search.run.completed_depth = DEPTH - 1;
    search.run.best = first;
    search.run.score = lost;
    search.run.pv = vec![first];
    let mut out = Vec::new();
    search.play_kept(&mut board, &mut out);
    assert_eq!(search.run.best, later, "a2a3 was played");
    assert_eq!(search.run.score, lost, "the score moved");
}

/// A carried line stands until a re-search searches its move again or another move reaches its
/// bound.
#[test]
fn a_carried_line_falls_to_its_own_move_or_to_one_reaching_its_bound() {
    let tt = Table::new(16).expect("a table");
    let stop = AtomicBool::new(false);
    let mut board = Position::new(Board::from_fen(QUEEN_HANGS).expect("a position"));
    let legal = generate_legal(&board);
    let (losing, saving) = (
        parse_uci(&legal, "a2a3").expect("legal"),
        parse_uci(&legal, "d4a4").expect("legal"),
    );
    let mut search = Search::new(&stop, &tt);
    search.begin(&board);
    let full = (-INFINITE, INFINITE);
    let saved = root(&mut search, &mut board, &[saving], full);
    for (moves, over, stands) in [
        (&[saving][..], 200, true),
        (&[saving][..], -200, false),
        (&[saving, losing][..], 200, false),
    ] {
        search.run.improved = Some(RootLine {
            mv: losing,
            score: saved + over,
            pv: vec![losing],
        });
        root(&mut search, &mut board, moves, full);
        assert_eq!(
            search.run.carried.is_some(),
            stands,
            "{moves:?} under a bound {over} from {saved}"
        );
    }
}

/// Nothing found better in one line reaches the next, which starts with nothing carried.
#[test]
fn a_line_starts_with_nothing_carried() {
    let tt = Table::new(16).expect("a table");
    let stop = AtomicBool::new(true);
    let mut board = Position::new(Board::from_fen(QUEEN_HANGS).expect("a position"));
    let legal = generate_legal(&board);
    let moves: Vec<Move> = legal.iter().collect();
    let mut search = Search::new(&stop, &tt);
    search.begin(&board);
    for planted in [&mut search.run.improved, &mut search.run.carried] {
        *planted = Some(RootLine {
            mv: moves[1],
            score: 0,
            pv: vec![moves[1]],
        });
    }
    let mut out = Vec::new();
    search.aspirate(&mut board, (&legal, &moves[..]), DEPTH, &mut out, None);
    assert!(search.run.aborted, "the line was not stopped");
    assert!(search.run.improved.is_none(), "a line found better remained");
    assert!(search.run.carried.is_none(), "a carried line remained");
}
