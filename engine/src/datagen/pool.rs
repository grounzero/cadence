// SPDX-License-Identifier: GPL-3.0-or-later

//! Games played on worker threads and written in number order, for both of datagen's writers.
//! Each game is a function of its number, so the order the workers finish in never reaches a file.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use super::{AHEAD, HASH_MB, MAX_THREADS, play, provenance};
use crate::tt::Table;
use std::io::{self, Write};

use crate::uci::SEARCH_STACK_BYTES;

/// How a run's games are handed out.
pub(crate) struct Plan {
    pub workers: usize,
    /// Games handed out past the next to be written; at least one, or the next would wait on itself.
    pub ahead: u64,
    pub games: u64,
    /// How long the writer waits for a game before it polls; `Duration::MAX` never polls.
    pub poll: Duration,
}

/// Where the games go, in number order.
pub(crate) trait Writer<T, E> {
    /// # Errors
    ///
    /// If the game cannot be written, which ends the run.
    fn write(&mut self, number: u64, game: T) -> Result<(), E>;

    /// True stops the handing out, and every game already handed out is still written.
    ///
    /// # Errors
    ///
    /// If the run cannot go on, which ends it.
    fn poll(&mut self) -> Result<bool, E>;
}

/// What a worker sends the writer.
enum Message<T> {
    Played(u64, T),
    NoTable,
    /// The game a worker was playing when it panicked, whose output will never arrive.
    Panicked(u64),
}

/// The games written, or the first failure, with a worker's panic text added where one panicked.
/// `fail` turns this pool's own failures into the writer's error type.
pub(crate) fn run<T: Send, E: Display>(
    plan: &Plan,
    play: &(dyn Fn(u64, &Table) -> T + Sync),
    writer: &mut dyn Writer<T, E>,
    fail: fn(String) -> E,
) -> Result<u64, E> {
    let dispenser = Dispenser::new(plan.ahead, plan.games);
    let (tx, rx) = mpsc::channel::<Message<T>>();
    thread::scope(|scope| {
        let mut handles = Vec::new();
        let mut result = Ok(0);
        for _ in 0..plan.workers {
            let tx = tx.clone();
            let dispenser = &dispenser;
            match spawn_search(scope, move || work(dispenser, &tx, play)) {
                Ok(handle) => handles.push(handle),
                Err(e) => {
                    result = Err(fail(e.to_string()));
                    break;
                }
            }
        }
        drop(tx);
        if result.is_ok() {
            result = write_in_order(plan, &dispenser, &rx, writer, fail);
        }
        // Every worker is released and joined here, so a panic is this run's error and not a
        // second panic at the scope's end.
        dispenser.stop();
        drop(rx);
        let mut panic = None;
        for handle in handles {
            if let Err(payload) = handle.join() {
                panic.get_or_insert_with(|| panic_text(payload.as_ref()));
            }
        }
        match (result, panic) {
            (Err(e), Some(text)) => Err(fail(format!("{e}: {text}"))),
            (Ok(_), Some(text)) => Err(fail(format!("a worker panicked: {text}"))),
            (result, None) => result,
        }
    })
}

/// Games from the dispenser until it hands out no more, each played with this worker's table.
fn work<T>(
    dispenser: &Dispenser,
    tx: &mpsc::Sender<Message<T>>,
    play: &(dyn Fn(u64, &Table) -> T + Sync),
) {
    let Some(tt) = Table::new(HASH_MB) else {
        let _ = tx.send(Message::NoTable);
        return;
    };
    while let Some(number) = dispenser.take() {
        let playing = Playing { number, tx };
        let game = play(number, &tt);
        drop(playing);
        if tx.send(Message::Played(number, game)).is_err() {
            return;
        }
    }
}

/// Held while a game is played, so a panic in it tells the writer which game will never come.
struct Playing<'a, T> {
    number: u64,
    tx: &'a mpsc::Sender<Message<T>>,
}

impl<T> Drop for Playing<'_, T> {
    fn drop(&mut self) {
        if thread::panicking() {
            let _ = self.tx.send(Message::Panicked(self.number));
        }
    }
}

/// Games arrive in whatever order the workers finish, and leave in number order. Once a poll stops
/// the handing out, the run ends at the last game handed out, which still arrives.
fn write_in_order<T, E>(
    plan: &Plan,
    dispenser: &Dispenser,
    rx: &mpsc::Receiver<Message<T>>,
    writer: &mut dyn Writer<T, E>,
    fail: fn(String) -> E,
) -> Result<u64, E> {
    let mut pending = BTreeMap::new();
    let mut written = 0;
    let mut due = plan.games;
    let mut last_poll = Instant::now();
    while written < due {
        let message = rx.recv_timeout(plan.poll);
        if last_poll.elapsed() >= plan.poll {
            last_poll = Instant::now();
            if writer.poll()? && due == plan.games {
                due = dispenser.stop();
            }
        }
        match message {
            Ok(Message::Played(number, game)) => {
                pending.insert(number, game);
            }
            Ok(Message::NoTable) => {
                return Err(fail("a worker's table could not be allocated".to_string()));
            }
            Ok(Message::Panicked(number)) => {
                return Err(fail(format!("game {number} panicked")));
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        }
        while let Some(game) = pending.remove(&written) {
            writer.write(written, game)?;
            written += 1;
        }
        dispenser.advance(written);
    }
    if written < due {
        return Err(fail(format!(
            "the workers stopped at game {written} of {due}"
        )));
    }
    Ok(written)
}

/// Hands out game numbers in order, none past the planned count, none `ahead` or more past the
/// next to be written, and none once stopped.
struct Dispenser {
    ahead: u64,
    state: Mutex<Dispensed>,
    moved: Condvar,
}

struct Dispensed {
    next: u64,
    games: u64,
    written: u64,
    stopped: bool,
}

impl Dispenser {
    fn new(ahead: u64, games: u64) -> Dispenser {
        Dispenser {
            ahead: ahead.max(1),
            state: Mutex::new(Dispensed {
                next: 0,
                games,
                written: 0,
                stopped: false,
            }),
            moved: Condvar::new(),
        }
    }

    /// The next game to be written is always inside the window, so its worker never waits on it.
    fn take(&self) -> Option<u64> {
        let mut state = self.lock();
        loop {
            if state.stopped || state.next >= state.games {
                return None;
            }
            if state.next < state.written.saturating_add(self.ahead) {
                state.next += 1;
                return Some(state.next - 1);
            }
            state = self
                .moved
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn advance(&self, written: u64) {
        self.lock().written = written;
        self.moved.notify_all();
    }

    /// How many were handed out, every one of which will arrive.
    fn stop(&self) -> u64 {
        let mut state = self.lock();
        state.stopped = true;
        self.moved.notify_all();
        state.next
    }

    /// The lock guards plain fields, which no panic can leave half-written.
    fn lock(&self) -> MutexGuard<'_, Dispensed> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Records are written in number order; `progress` is called from the writing thread.
///
/// # Errors
///
/// If `out` cannot be written, a worker cannot be started or its table cannot be allocated.
pub fn generate(
    seed: u64,
    games: u64,
    threads: usize,
    out: &mut dyn Write,
    progress: &mut dyn FnMut(u64),
) -> io::Result<()> {
    let line_for = |number: u64, tt: &Table| play(seed, number, tt).line();
    generate_with(seed, games, threads, AHEAD, out, progress, &line_for)
}

/// `line_for` makes a game's record line, so a test can hold a game back or make one panic.
fn generate_with(
    seed: u64,
    games: u64,
    threads: usize,
    ahead: u64,
    out: &mut dyn Write,
    progress: &mut dyn FnMut(u64),
    line_for: &(dyn Fn(u64, &Table) -> String + Sync),
) -> io::Result<()> {
    writeln!(out, "{}", provenance(seed, games))?;
    let plan = Plan {
        workers: workers(threads, games),
        ahead,
        games,
        poll: Duration::MAX,
    };
    run(
        &plan,
        line_for,
        &mut Lines { out, progress },
        io::Error::other::<String>,
    )?;
    out.flush()
}

/// The text file's writer: a line a game, and the count so far after each.
struct Lines<'a> {
    out: &'a mut dyn Write,
    progress: &'a mut dyn FnMut(u64),
}

/// A panic's message, where it carried one.
pub(crate) fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "no message".to_string()
    }
}

/// Every thread that searches, on the stack a `go` gives its search.
///
/// # Errors
///
/// If the thread cannot be started.
pub fn spawn_search<'scope, T: Send + 'scope>(
    scope: &'scope thread::Scope<'scope, '_>,
    work: impl FnOnce() -> T + Send + 'scope,
) -> io::Result<thread::ScopedJoinHandle<'scope, T>> {
    thread::Builder::new()
        .stack_size(SEARCH_STACK_BYTES)
        .spawn_scoped(scope, work)
}

/// Each worker holds a stack and a table before it asks for a game, so none start for no games.
fn workers(threads: usize, games: u64) -> usize {
    threads
        .clamp(1, MAX_THREADS)
        .min(usize::try_from(games).unwrap_or(usize::MAX))
}

impl Writer<String, io::Error> for Lines<'_> {
    fn write(&mut self, number: u64, line: String) -> io::Result<()> {
        writeln!(self.out, "{line}")?;
        (self.progress)(number + 1);
        Ok(())
    }

    fn poll(&mut self) -> io::Result<bool> {
        Ok(false)
    }
}

#[cfg(test)]
mod tests {

    use std::sync::Mutex;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::spawn_search;
    use super::{generate_with, workers};
    use crate::datagen::command::USAGE;
    use crate::datagen::{HASH_MB, MAX_THREADS, play, provenance};
    use crate::tt::Table;

    /// A game that panics ends the run with an error naming it, at one thread and at three, rather
    /// than leaving the writer waiting for its record.
    #[test]
    fn a_panicking_game_ends_the_run_naming_it() {
        for threads in [1, 3] {
            let (tx, rx) = std::sync::mpsc::channel();
            thread::spawn(move || {
                let line_for = |number: u64, _: &Table| {
                    assert!(number != 3, "game 3 cannot be played");
                    format!("game {number}")
                };
                let mut out = Vec::new();
                let run = generate_with(1, 8, threads, 4, &mut out, &mut |_| {}, &line_for);
                let _ = tx.send(run.map_err(|e| e.to_string()));
            });
            let ended = rx.recv_timeout(Duration::from_secs(30));
            let run = ended.unwrap_or_else(|e| panic!("{threads} threads: no end: {e}"));
            let error = run.expect_err("a run with a panicking game succeeded");
            assert!(
                error.contains("game 3 panicked"),
                "{threads} threads: {error}"
            );
            assert!(
                error.contains("cannot be played"),
                "{threads} threads: {error}"
            );
        }
        let line_for = |number: u64, _: &Table| format!("game {number}");
        let mut out = Vec::new();
        generate_with(1, 8, 3, 4, &mut out, &mut |_| {}, &line_for).expect("the control");
    }

    /// The helper gives a search the stack a `go` gives it, and the game is the same game.
    #[test]
    fn a_game_on_a_search_thread_is_the_game_played_here() {
        let here = play(3, 1, &Table::new(HASH_MB).expect("a table"));
        let there = thread::scope(|scope| {
            let spawned =
                spawn_search(scope, || play(3, 1, &Table::new(HASH_MB).expect("a table")));
            spawned.expect("spawns").join().expect("joins")
        });
        assert_eq!(there, here);
    }

    #[test]
    fn workers_number_at_most_the_games_and_the_maximum() {
        assert_eq!(workers(100_000, 0), 0, "no games, no workers");
        assert_eq!(workers(100_000, 1), 1);
        assert_eq!(workers(100_000, 1_000_000), MAX_THREADS);
        assert_eq!(workers(0, 10), 1);
        assert_eq!(workers(4, 10), 4);
        assert!(USAGE.ends_with(&format!("and to {MAX_THREADS}")), "{USAGE}");
    }

    /// Game 0 is held until the others have started every game the window allows, and a while
    /// longer, so a worker that ran past the window shows in what had started.
    #[test]
    fn holding_game_zero_back_keeps_every_worker_inside_the_window() {
        const AHEAD_HERE: u64 = 8;
        const GAMES: u64 = 64;
        let started = Mutex::new(Vec::new());
        let held = Mutex::new(Vec::new());
        let line_for = |number: u64, _: &Table| {
            started.lock().expect("a lock").push(number);
            if number == 0 {
                let deadline = Instant::now() + Duration::from_secs(30);
                while (started.lock().expect("a lock").len() as u64) < AHEAD_HERE
                    && Instant::now() < deadline
                {
                    thread::sleep(Duration::from_millis(1));
                }
                thread::sleep(Duration::from_millis(200));
                let snapshot = started.lock().expect("a lock").clone();
                *held.lock().expect("a lock") = snapshot;
            }
            format!("game {number}")
        };
        let mut out = Vec::new();
        let run = generate_with(1, GAMES, 3, AHEAD_HERE, &mut out, &mut |_| {}, &line_for);
        run.expect("a run into memory");

        let mut held = held.into_inner().expect("a lock");
        held.sort_unstable();
        assert_eq!(
            held,
            (0..AHEAD_HERE).collect::<Vec<_>>(),
            "started while held"
        );
        let lines: Vec<&str> = std::str::from_utf8(&out).expect("utf-8").lines().collect();
        let names: Vec<String> = (0..GAMES).map(|n| format!("game {n}")).collect();
        assert_eq!(lines[1..], names, "written in number order");
    }

    /// A writer that fails releases every worker the window holds, so the run ends.
    #[test]
    fn a_failed_write_ends_a_run_whose_workers_are_held() {
        const GAMES: u64 = 64;
        let mut room = vec![0_u8; provenance(1, GAMES).len() + "\ngame 0\n".len()];
        let mut out: &mut [u8] = &mut room;
        let line_for = |number: u64, _: &Table| format!("game {number}");
        let run = generate_with(1, GAMES, 3, 2, &mut out, &mut |_| {}, &line_for);
        assert!(run.is_err(), "the second record did not fit");
    }
}
