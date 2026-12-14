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
use crate::search::{Learned, Limits, Play, Search, Settings, sealed};
use crate::tt::Table;

/// Play's copy of the search but for keeping a later root move, as datagen's copies do.
#[derive(Clone, Copy)]
struct Keeps;

impl sealed::Sealed for Keeps {}

impl Settings for Keeps {
    const SOFT_STAND_PAT: bool = false;
    const TABLE_MARGINS: bool = false;
    const KEEPS_LATER: bool = true;
}

/// How far each bench position's game runs.
const PLIES: usize = 30;

/// The cases a stop that cuts an iteration short meets, each counted where it decided the move.
#[derive(Debug, Default)]
struct Cases {
    /// A later move played from the iteration's first window, after the first move beat alpha.
    first_window: usize,
    /// A later move played from an aspiration re-search.
    research: usize,
    /// A later move played after the first move failed low.
    first_failed_low: usize,
    /// A later move unlike the completed one in noisiness, so not played.
    unlike: usize,
    /// A re-search after a later move failed high, cut before a later move beat alpha.
    failed_high_then_cut: usize,
    /// A later move cut in its open re-search after it beat its null window, so not played.
    null_winner_cut: usize,
}

fn node_limit(nodes: u64) -> Limits {
    Limits {
        nodes: Some(nodes),
        ..Limits::default()
    }
}

/// The move the trace says a stop that cut an iteration short plays, read from each root move's
/// score and the alpha it faced rather than from the PV row, with the case counted.
fn expected(trace: &[RootStep], completed: Move, cases: &mut Cases) -> Move {
    let windows: Vec<usize> = (0..trace.len())
        .filter(|&i| matches!(trace[i], RootStep::Window { .. }))
        .collect();
    let last = *windows.last().expect("a window");
    let RootStep::Window { depth, .. } = trace[last] else {
        unreachable!("a window")
    };
    // The window before, where it searched the same depth, which makes the last a re-search.
    let before = windows
        .len()
        .checked_sub(2)
        .map(|i| windows[i])
        .filter(|&i| matches!(trace[i], RootStep::Window { depth: d, .. } if d == depth));
    let steps = &trace[last + 1..];
    let mut later = None;
    let mut first_failed_low = false;
    for (i, &step) in steps.iter().enumerate() {
        match step {
            RootStep::Searched { mv, faced, score } => {
                if i == 0 {
                    assert_eq!(mv, completed, "the completed move is searched first");
                    first_failed_low = score <= faced;
                } else if score > faced {
                    later = Some(mv);
                }
            }
            RootStep::Cut { mv, won_null } => {
                if i == 0 {
                    assert_eq!(mv, completed, "the completed move is searched first");
                }
                if won_null {
                    cases.null_winner_cut += 1;
                }
            }
            RootStep::Window { .. } => unreachable!("one window"),
        }
    }
    match later {
        Some(mv) if mv.is_noisy() != completed.is_noisy() => {
            cases.unlike += 1;
            completed
        }
        Some(mv) => {
            cases.research += usize::from(before.is_some());
            cases.first_failed_low += usize::from(first_failed_low);
            cases.first_window += usize::from(before.is_none() && !first_failed_low);
            mv
        }
        None => {
            let failed_high = before.is_some_and(|b| {
                let RootStep::Window { beta, .. } = trace[b] else {
                    return false;
                };
                trace[b + 1..last].iter().any(|&step| {
                    matches!(step, RootStep::Searched { mv, score, .. }
                        if mv != completed && score >= beta)
                })
            });
            cases.failed_high_then_cut += usize::from(failed_high);
            completed
        }
    }
}

/// Along each bench position's game at datagen's node count, a stop that cuts an iteration short
/// plays what the trace says, with the completed iteration's score, line and tree; the same search
/// without the switch plays the completed iteration's move.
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
            assert_eq!(on.score(), off.score(), "{at}");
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
        ("from a first window", cases.first_window),
        ("from a re-search", cases.research),
        ("after the first move failed low", cases.first_failed_low),
        ("unlike in noisiness", cases.unlike),
        ("a re-search after a fail high", cases.failed_high_then_cut),
        ("a null-window winner cut", cases.null_winner_cut),
    ] {
        assert!(n > 0, "no stop met the case {case}: {cases:?}");
    }
}

/// At two lines the switch changes nothing, though at some stops the root's row names a move
/// that one line would have played.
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

/// One search of `fen` stopped by a movetime or by a stop sent from another thread: the move it
/// played, the move it should have, and whether the stop cut an iteration short.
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

/// Under a movetime stop and a stop sent from another thread, a stop plays what the trace says
/// with the switch, and the completed iteration's move without it. A clock rarely starts an
/// iteration it cannot finish, so only the sent stop is held to cutting one short.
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
