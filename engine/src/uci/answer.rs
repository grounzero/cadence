// SPDX-License-Identifier: GPL-3.0-or-later

//! The `bestmove` that is owed for every `go`, given exactly once. The search thread gives it as it
//! ends; where that thread is held up, as by a blocked tablebase read, the session or its deadline
//! thread gives it.

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use crate::sync::{lock, unpoisoned};
use std::time::{Duration, Instant};

use cadence_core::{Move, MoveList, to_uci};

use super::say::say;

/// A search reads its stop flag at every node and ends long before this. So only a thread held up
/// by something else, such as a blocked tablebase read, is given up on.
pub(super) const STOP_WAIT: Duration = Duration::from_secs(1);

/// Added to the search's own hard deadline, so that only a thread that is held up is answered for.
pub(super) const DEADLINE_GRACE: Duration = Duration::from_millis(100);

pub(super) struct Answer {
    given: AtomicBool,
    /// When the answer was printed, which is when the clock for this move stopped.
    given_at: Mutex<Option<Instant>>,
    /// The best move of the last depth the search finished, or `Move::NULL` before the first.
    pub(super) standing: Mutex<Move>,
    legal: MoveList,
    chess960: bool,
    /// The first `searchmoves` move or the first legal one, for a thread held up before it finishes
    /// a depth.
    fallback: String,
    finished: Mutex<bool>,
    done: Condvar,
}

impl Answer {
    pub(super) fn new(legal: MoveList, chess960: bool, fallback: String) -> Answer {
        Answer {
            given: AtomicBool::new(false),
            given_at: Mutex::new(None),
            standing: Mutex::new(Move::NULL),
            legal,
            chess960,
            fallback,
            finished: Mutex::new(false),
            done: Condvar::new(),
        }
    }

    pub(super) fn given(&self) -> bool {
        self.given.load(Ordering::SeqCst)
    }

    pub(super) fn given_at(&self) -> Option<Instant> {
        *lock(&self.given_at)
    }

    /// The search thread's own answer, dropped if the session has already given one.
    pub(super) fn give(&self, line: &str) {
        if !self.given.swap(true, Ordering::SeqCst) {
            say(format_args!("{line}"));
            *lock(&self.given_at) = Some(Instant::now());
        }
    }

    /// Answers for a thread that is held up, and names no ponder move.
    pub(super) fn give_standing(&self, why: &str) {
        if self.given.swap(true, Ordering::SeqCst) {
            return;
        }
        let standing = *lock(&self.standing);
        let spelled = if standing == Move::NULL {
            self.fallback.clone()
        } else {
            to_uci(standing, &self.legal, self.chess960)
        };
        say(format_args!(
            "info string {why}, so it is answered from its last completed iteration"
        ));
        say(format_args!("bestmove {spelled}"));
        *lock(&self.given_at) = Some(Instant::now());
    }

    /// Returns true where the search thread finished within `wait`.
    pub(super) fn wait(&self, wait: Duration) -> bool {
        let finished = lock(&self.finished);
        let (finished, _) = unpoisoned(
            self.done
                .wait_timeout_while(finished, wait, |finished| !*finished),
        );
        *finished
    }

    fn finish(&self) {
        *lock(&self.finished) = true;
        self.done.notify_all();
    }
}

/// Held by the search thread, so that the session hears of its end however it ends.
pub(super) struct Finishing<'a>(pub(super) &'a Answer);

impl Drop for Finishing<'_> {
    fn drop(&mut self) {
        self.0.finish();
    }
}

/// Drops the search's `info` lines once the answer is given, because none should follow a
/// `bestmove`. A line already past the check when another thread answers can still be printed after
/// it.
pub(super) struct Gated<'a> {
    pub(super) answer: &'a Answer,
    pub(super) out: io::Stdout,
}

impl Write for Gated<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.answer.given() {
            return Ok(buf.len());
        }
        self.out.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }

    /// Passed on whole, because `Stdout` then writes it under one lock and no other line can land
    /// inside it.
    fn write_fmt(&mut self, args: std::fmt::Arguments<'_>) -> io::Result<()> {
        if self.answer.given() {
            return Ok(());
        }
        self.out.write_fmt(args)
    }
}

/// Stops the search and answers for it if it has not finished by `deadline`.
pub(super) fn watch(answer: &Arc<Answer>, stop: &Arc<AtomicBool>, deadline: Instant) {
    let (answer, stop) = (Arc::clone(answer), Arc::clone(stop));
    let started = std::thread::Builder::new()
        .name("deadline".to_string())
        .spawn(move || {
            if !answer.wait(deadline.saturating_duration_since(Instant::now())) {
                stop.store(true, Ordering::Relaxed);
                answer.give_standing("the search is held up past its deadline");
            }
        });
    if let Err(e) = started {
        say(format_args!(
            "info string go: could not start the deadline watch: {e}"
        ));
    }
}
