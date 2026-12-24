// SPDX-License-Identifier: GPL-3.0-or-later

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use cadence_core::Move;
use cadence_core::position::Board;

use super::RootStep;
use crate::bench::positions;
use crate::datagen::NODES;
use crate::datagen::game::ending;
use crate::position::Position;
use crate::score::{self, INFINITE, Score};
use crate::search::{Learned, Limits, Play, Search, Settings, sealed};
use crate::transposition_table::Table;

/// The same as play, except that it keeps a later root move, as data generation does.
#[derive(Clone, Copy)]
struct Keeps;

impl sealed::Sealed for Keeps {}

impl Settings for Keeps {
    const SOFT_STAND_PAT: bool = false;
    const TABLE_MARGINS: bool = false;
    const KEEPS_LATER: bool = true;
    type Kept = sealed::Evidence;
}

const PLIES: usize = 30;

/// Counts how often each case decided the move, because a test that never met a case would prove
/// nothing about it.
#[derive(Debug, Default)]
struct Cases {
    /// A later move beat alpha in the iteration's first window, after the first move had too.
    first_window: usize,
    /// A later move beat alpha in a window that had been widened.
    research: usize,
    /// A later move beat alpha after the first move had failed to.
    first_failed_low: usize,
    /// A move had beaten alpha in a null window and was stopped while being searched again.
    winner: usize,
    /// A move had beaten an earlier window of the same iteration.
    failed_high: usize,
    /// A move was passed over because only one of it and the completed iteration's move is a
    /// capture.
    unlike: usize,
    /// What an earlier window said of a move was dropped, because the last window searched it
    /// again.
    searched_again: usize,
}

fn node_limit(nodes: u64) -> Limits {
    Limits {
        nodes: Some(nodes),
        ..Limits::default()
    }
}

fn windows(trace: &[RootStep]) -> Vec<(u32, Score, Score, &[RootStep])> {
    let starts: Vec<usize> = (0..trace.len())
        .filter(|&i| matches!(trace[i], RootStep::Window { .. }))
        .collect();
    let mut out = Vec::new();
    for (k, &i) in starts.iter().enumerate() {
        let RootStep::Window { depth, alpha, beta } = trace[i] else {
            unreachable!("a window")
        };
        let end = starts.get(k + 1).copied().unwrap_or(trace.len());
        out.push((depth, alpha, beta, &trace[i + 1..end]));
    }
    out
}

/// Works out the move that should be played from the recorded scores alone, so that it does not
/// rely on the table's line or on what the search kept.
fn expected(trace: &[RootStep], completed: Move, cases: &mut Cases) -> Move {
    let all = windows(trace);
    let &(depth, _, _, steps) = all.last().expect("a window");
    let iteration: Vec<_> = all.iter().rev().take_while(|w| w.0 == depth).collect();
    // The earlier windows, oldest first. A move that beat one is remembered, and a window nothing
    // beat wipes it out.
    let mut failed_high = None;
    for &&(_, alpha, beta, earlier) in iteration.iter().skip(1).rev() {
        let mut best: Option<(Move, Score)> = None;
        for &step in earlier {
            if let RootStep::Searched { mv, score, .. } = step
                && best.is_none_or(|(_, b)| score > b)
            {
                best = Some((mv, score));
            }
        }
        let (mv, score) = best.expect("a finished window searched a move");
        if score >= beta {
            failed_high = Some((mv, score));
        } else {
            assert!(score <= alpha, "an earlier window of the iteration failed");
            failed_high = None;
        }
    }
    // If the last window searched that move to the end, its new score counts instead.
    for &step in steps {
        if let RootStep::Searched { mv, .. } = step
            && failed_high.is_some_and(|(kept, _)| kept == mv)
        {
            cases.searched_again += 1;
            failed_high = None;
        }
    }
    let mut row = None;
    let mut cut = (-INFINITE, None);
    let mut first_failed_low = false;
    for (i, &step) in steps.iter().enumerate() {
        match step {
            RootStep::Searched { mv, faced, score } => {
                if i == 0 {
                    assert_eq!(mv, completed, "the completed move is searched first");
                    first_failed_low = score <= faced;
                }
                if score > faced {
                    row = Some(mv);
                }
            }
            RootStep::Cut {
                mv,
                faced,
                won_null,
            } => {
                if i == 0 {
                    assert_eq!(mv, completed, "the completed move is searched first");
                }
                cut = (faced, won_null.then_some(mv));
            }
            RootStep::Window { .. } => unreachable!("one window"),
        }
    }
    // Highest score first. On a tie, the most recent evidence wins.
    let mut candidates: Vec<(Score, u8, Move)> = Vec::new();
    if let Some(winner) = cut.1 {
        candidates.push((score::raised_by(cut.0, 1), 0, winner));
    }
    if let Some(mv) = row {
        candidates.push((cut.0, 1, mv));
    }
    if let Some((mv, bound)) = failed_high {
        candidates.push((bound, 2, mv));
    }
    candidates.sort_by_key(|&(bound, rank, _)| (std::cmp::Reverse(bound), rank));
    for (_, rank, mv) in candidates {
        if mv == completed {
            return completed;
        }
        if mv.is_noisy() != completed.is_noisy() {
            cases.unlike += 1;
            continue;
        }
        match rank {
            0 => cases.winner += 1,
            1 => {
                let research = iteration.len() > 1;
                cases.research += usize::from(research);
                cases.first_failed_low += usize::from(first_failed_low);
                cases.first_window += usize::from(!research && !first_failed_low);
            }
            _ => cases.failed_high += 1,
        }
        return mv;
    }
    completed
}

#[test]
fn a_stop_plays_a_later_root_move_where_the_trace_says_and_only_with_the_switch() {
    let (on_tt, off_tt) = (
        Table::new(16).expect("a table"),
        Table::new(16).expect("a table"),
    );
    let mut cases = Cases::default();
    let mut differed = 0;
    for fen in positions() {
        on_tt.clear();
        off_tt.clear();
        let stop = AtomicBool::new(false);
        let mut on = Search::with_settings(&stop, &on_tt, Keeps);
        let mut off = Search::new(&stop, &off_tt);
        on.set_limits(node_limit(NODES));
        off.set_limits(node_limit(NODES));
        let (mut on_learned, mut off_learned) = (Learned::new(), Learned::new());
        on.swap_learned(&mut on_learned);
        off.swap_learned(&mut off_learned);
        let mut board = Position::new(Board::from_fen(fen).expect("a bench position"));
        for ply in 0..PLIES {
            if ending(&board).is_some() {
                break;
            }
            let played = on.run(&mut board, &mut io::sink());
            let plain = off.run(&mut board, &mut io::sink());
            let at = format!("{fen}, ply {ply}");
            assert_eq!(on.iteration_roots(), off.iteration_roots(), "{at}");
            assert_eq!(on.reported_score(), off.reported_score(), "{at}");
            assert_eq!(on.run.nodes, off.run.nodes, "{at}");
            let &(completed, _) = on.iteration_roots().last().expect("a completed iteration");
            assert_eq!(plain, completed, "{at}: without the switch");
            let want = if on.run.aborted {
                expected(&on.run.trace, completed, &mut cases)
            } else {
                completed
            };
            assert_eq!(played, want, "{at}: with the switch");
            assert_eq!(on.pv().first(), Some(&played), "{at}");
            differed += usize::from(played != plain);
            board.play(played);
        }
        on.swap_learned(&mut on_learned);
        off.swap_learned(&mut off_learned);
    }
    assert!(differed > 0, "no stop played a later root move");
    for (case, n) in [
        ("the row's move from a first window", cases.first_window),
        ("the row's move from a re-search", cases.research),
        ("the row's move after a fail low", cases.first_failed_low),
        ("a null-window winner cut in its re-search", cases.winner),
        ("an earlier window's fail high", cases.failed_high),
        ("a candidate unlike in noisiness", cases.unlike),
        ("an earlier fail high searched again", cases.searched_again),
    ] {
        assert!(n > 0, "no stop met the case {case}: {cases:?}");
    }
}

/// With two lines a later move must not be kept, although at some stops the table's line names one
/// that a single line would have played.
#[test]
fn a_second_line_keeps_the_completed_iteration_s_move() {
    let tt = Table::new(16).expect("a table");
    let mut named = 0;
    for fen in positions() {
        for nodes in [2_000, NODES, 12_000] {
            tt.clear();
            let stop = AtomicBool::new(false);
            let mut search = Search::with_settings(&stop, &tt, Keeps);
            search.set_limits(node_limit(nodes));
            search.set_multipv(2);
            let mut board = Position::new(Board::from_fen(fen).expect("a bench position"));
            let best = search.run(&mut board, &mut io::sink());
            let Some(&(completed, _)) = search.iteration_roots().last() else {
                continue;
            };
            assert_eq!(best, completed, "{fen}, {nodes} nodes");
            let Some(&first) = search.table.line(0).first() else {
                continue;
            };
            let like = first.is_noisy() == completed.is_noisy();
            named += usize::from(search.run.aborted && first != completed && like);
        }
    }
    assert!(named > 0, "no stop's row named another move");
}

fn stopped<S: Settings>(
    settings: S,
    fen: &str,
    by_command: bool,
    tt: &Table,
    cases: &mut Cases,
) -> Option<(Move, Move, bool)> {
    tt.clear();
    let stop = AtomicBool::new(false);
    let mut search = Search::with_settings(&stop, tt, settings);
    search.set_limits(Limits {
        movetime: (!by_command).then_some(20),
        infinite: by_command,
        ..Limits::default()
    });
    let mut board = Position::new(Board::from_fen(fen).expect("a bench position"));
    let best = thread::scope(|s| {
        if by_command {
            s.spawn(|| {
                thread::sleep(Duration::from_millis(20));
                stop.store(true, Ordering::Relaxed);
            });
        }
        search.run(&mut board, &mut io::sink())
    });
    let &(completed, _) = search.iteration_roots().last()?;
    let cut = search.run.aborted;
    let want = if S::KEEPS_LATER && cut {
        expected(&search.run.trace, completed, cases)
    } else {
        completed
    };
    Some((best, want, cut))
}

/// A search with a time limit rarely starts an iteration it cannot finish, so only the `stop`
/// command is required to cut one short.
#[test]
fn time_and_command_stops_play_as_the_trace_says() {
    let tt = Table::new(16).expect("a table");
    let mut cases = Cases::default();
    let mut cut_by_command = 0;
    for fen in positions().into_iter().take(12) {
        for by_command in [false, true] {
            let at = format!("{fen}, by command {by_command}");
            if let Some((best, want, cut)) = stopped(Keeps, fen, by_command, &tt, &mut cases) {
                assert_eq!(best, want, "{at}, with the switch");
                cut_by_command += usize::from(by_command && cut);
            }
            if let Some((best, want, _)) = stopped(Play, fen, by_command, &tt, &mut cases) {
                assert_eq!(best, want, "{at}, without the switch");
            }
        }
    }
    assert!(
        cut_by_command > 0,
        "no stop sent from another thread cut an iteration short"
    );
}
