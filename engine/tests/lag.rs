// SPDX-License-Identifier: GPL-3.0-or-later

//! Lag is the time a move costs beyond the engine's own thinking. The session works it out from the
//! clocks that `go` gives, so it needs two clocks of the same side in one game.

use cadence_engine::uci::Session;

/// The most one move's reading counts for, so that a single stall does not make the engine keep
/// back too much time.
const MOST: u64 = 500;

fn session() -> Session {
    let mut s = Session::new();
    s.handle_line("ucinewgame");
    s
}

/// The clock fell by 800 ms over a move that was stopped at once, so nearly all of that is lag, and
/// the reading is held to the limit.
#[test]
fn the_lag_is_what_the_clock_lost_beyond_the_thinking() {
    let mut s = session();
    s.handle_line("position startpos");
    s.handle_line("go wtime 1000 btime 1000");
    s.handle_line("position startpos moves e2e4 e7e5");
    s.handle_line("go wtime 200 btime 1000");
    s.handle_line("stop");
    assert_eq!(s.measured_lag(), Some(MOST));
    s.handle_line("ucinewgame");
    assert_eq!(s.measured_lag(), None, "a new game starts unmeasured");
}

#[test]
fn a_clock_that_lost_only_the_thinking_reads_as_no_lag() {
    let mut s = session();
    s.handle_line("position startpos");
    s.handle_line("go wtime 1000 btime 1000");
    s.handle_line("position startpos moves e2e4 e7e5");
    s.handle_line("go wtime 1000 btime 1000");
    s.handle_line("stop");
    assert_eq!(s.measured_lag(), Some(0));
}

/// The second `go` is for the other side, so its clock says nothing about this side's move.
#[test]
fn the_other_side_s_clock_measures_nothing() {
    let mut s = session();
    s.handle_line("position startpos");
    s.handle_line("go wtime 1000 btime 1000");
    s.handle_line("position startpos moves e2e4");
    s.handle_line("go wtime 1000 btime 200");
    s.handle_line("stop");
    assert_eq!(s.measured_lag(), None);
}

/// The GUI works out the clock of a `go ponder` before the server has charged the last move, so
/// it shows no loss and must not be read as none.
#[test]
fn a_ponder_s_clock_is_not_read() {
    let mut s = session();
    s.handle_line("setoption name Ponder value true");
    s.handle_line("position startpos");
    s.handle_line("go wtime 1000 btime 1000");
    s.handle_line("position startpos moves e2e4 e7e5");
    s.handle_line("go ponder wtime 1000 btime 1000");
    assert_eq!(s.measured_lag(), None);
    s.handle_line("stop");
}

/// The move before a ponder that missed is measured by the next clock the server gives.
#[test]
fn a_ponder_that_missed_leaves_the_move_before_it_to_be_measured() {
    let mut s = session();
    s.handle_line("setoption name Ponder value true");
    s.handle_line("position startpos");
    s.handle_line("go wtime 1000 btime 1000");
    s.handle_line("position startpos moves e2e4 e7e5");
    s.handle_line("go ponder wtime 1000 btime 1000");
    s.handle_line("stop");
    s.handle_line("position startpos moves e2e4 d7d5");
    s.handle_line("go wtime 200 btime 1000");
    s.handle_line("stop");
    assert_eq!(s.measured_lag(), Some(MOST));
}

/// Three moves lost 1,400 ms between them, so each lost 466 at most. Read as one move's loss, or as
/// two moves', that would be held to the limit of 500.
#[test]
fn moves_made_on_ponder_hits_share_what_the_clock_lost() {
    let mut s = session();
    s.handle_line("setoption name Ponder value true");
    s.handle_line("position startpos");
    s.handle_line("go wtime 10000 btime 10000");
    s.handle_line("position startpos moves e2e4 e7e5");
    s.handle_line("go ponder wtime 10000 btime 10000");
    s.handle_line("ponderhit");
    s.handle_line("position startpos moves e2e4 e7e5 g1f3 b8c6");
    s.handle_line("go ponder wtime 10000 btime 10000");
    s.handle_line("ponderhit");
    s.handle_line("position startpos moves e2e4 e7e5 g1f3 b8c6 f1c4 f8c5");
    s.handle_line("go wtime 8600 btime 10000");
    s.handle_line("stop");
    let lag = s.measured_lag().expect("a reading");
    assert!((200..=466).contains(&lag), "{lag}");
}

/// The clock of a `go ponder` is the GUI's own sum, so a move that has only that clock cannot be
/// measured by the next one.
#[test]
fn a_ponder_hit_with_no_move_before_it_measures_nothing() {
    let mut s = session();
    s.handle_line("setoption name Ponder value true");
    s.handle_line("position startpos moves e2e4 e7e5");
    s.handle_line("go ponder wtime 1000 btime 1000");
    s.handle_line("ponderhit");
    s.handle_line("position startpos moves e2e4 e7e5 g1f3 b8c6");
    s.handle_line("go wtime 200 btime 1000");
    s.handle_line("stop");
    assert_eq!(s.measured_lag(), None);
}

/// A `go ponder` that is stopped with no `ponderhit` was never a move played on the engine's own
/// clock, so its time says nothing.
#[test]
fn a_ponder_that_missed_measures_nothing() {
    let mut s = session();
    s.handle_line("setoption name Ponder value true");
    s.handle_line("position startpos moves e2e4 e7e5");
    s.handle_line("go ponder wtime 1000 btime 1000");
    s.handle_line("stop");
    s.handle_line("position startpos moves e2e4 e7e5 g1f3 b8c6");
    s.handle_line("go wtime 200 btime 1000");
    s.handle_line("stop");
    assert_eq!(s.measured_lag(), None);
}
