// SPDX-License-Identifier: GPL-3.0-or-later

//! Plays games on several threads and writes them in number order. Each game depends only on its
//! number, so the order in which the threads finish never reaches a file.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::io;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use super::HASH_MB;
use crate::search::search_thread;
use crate::sync::{lock, unpoisoned};
use crate::transposition_table::Table;

pub(crate) struct Plan {
    pub workers: usize,
    /// How many games may be handed out and not yet written, counting the next one to be written.
    /// It is at least one, or that game could never be handed out.
    pub ahead: u64,
    pub games: u64,
    /// How long the writer waits before it polls. `Duration::MAX` never polls.
    pub poll: Duration,
}

/// Is given the games in number order, whatever order they finish in.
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

enum Message<T> {
    Played(u64, T),
    NoTable,
    /// The game being played, sent so that the writer does not wait for ever for a game that will
    /// not come.
    Panicked(u64),
}

/// Returns how many games were written. `fail` turns the pool's own failures into the writer's
/// error type.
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
        // Every worker is released and joined here, so that a panic becomes this run's error and
        // not a second panic when the scope ends.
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

/// Held while a game is played, so that if the game panics, dropping this tells the writer which
/// game will never come.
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

/// Games arrive in the order the workers finish them and are held until their turn. A stop lowers
/// `due` to the number already handed out, all of which still arrive.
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

/// Hands out game numbers in order, and makes a worker wait when its game would be `ahead` or more
/// past the next one to be written.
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

    /// The next game to be written can always be handed out, so the workers can never all be
    /// waiting for it.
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
            state = unpoisoned(self.moved.wait(state));
        }
    }

    fn advance(&self, written: u64) {
        self.lock().written = written;
        self.moved.notify_all();
    }

    /// Returns how many games were handed out, every one of which will arrive.
    fn stop(&self) -> u64 {
        let mut state = self.lock();
        state.stopped = true;
        self.moved.notify_all();
        state.next
    }

    fn lock(&self) -> MutexGuard<'_, Dispensed> {
        lock(&self.state)
    }
}

pub(crate) fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "no message".to_string()
    }
}

/// Starts a thread with the stack a search needs, which is more than a thread is given by default.
///
/// # Errors
///
/// If the thread cannot be started.
pub fn spawn_search<'scope, T: Send + 'scope>(
    scope: &'scope thread::Scope<'scope, '_>,
    work: impl FnOnce() -> T + Send + 'scope,
) -> io::Result<thread::ScopedJoinHandle<'scope, T>> {
    search_thread().spawn_scoped(scope, work)
}

#[cfg(test)]
mod tests {

    use std::sync::Mutex;
    use std::thread;
    use std::time::{Duration, Instant};

    use cadence_core::position::Board;

    use super::{Plan, Writer, run, spawn_search};
    use crate::datagen::game::play;
    use crate::datagen::{HASH_MB, NODES};
    use crate::position::Position;
    use crate::transposition_table::Table;

    /// `room` is how many games it takes before a write fails.
    struct Kept {
        games: Vec<String>,
        room: usize,
    }

    impl Writer<String, String> for Kept {
        fn write(&mut self, _: u64, game: String) -> Result<(), String> {
            if self.games.len() == self.room {
                return Err("no room".to_string());
            }
            self.games.push(game);
            Ok(())
        }

        fn poll(&mut self) -> Result<bool, String> {
            Ok(false)
        }
    }

    fn plan(workers: usize, ahead: u64, games: u64) -> Plan {
        Plan {
            workers,
            ahead,
            games,
            poll: Duration::MAX,
        }
    }

    /// Returns how the run ended and what the writer had taken by then.
    fn run_with(
        plan: &Plan,
        room: usize,
        game: &(dyn Fn(u64, &Table) -> String + Sync),
    ) -> (Result<u64, String>, Vec<String>) {
        let mut kept = Kept {
            games: Vec::new(),
            room,
        };
        let ended = run(plan, game, &mut kept, |e| e);
        (ended, kept.games)
    }

    /// The run is given thirty seconds to end, because the fault would be a writer that waits for
    /// ever for the game that panicked.
    #[test]
    fn a_panicking_game_ends_the_run_naming_it() {
        for workers in [1, 3] {
            let (tx, rx) = std::sync::mpsc::channel();
            thread::spawn(move || {
                let game = |number: u64, _: &Table| {
                    assert!(number != 3, "game 3 cannot be played");
                    format!("game {number}")
                };
                let (ended, _) = run_with(&plan(workers, 4, 8), usize::MAX, &game);
                let _ = tx.send(ended);
            });
            let ended = rx.recv_timeout(Duration::from_secs(30));
            let ended = ended.unwrap_or_else(|e| panic!("{workers} workers: no end: {e}"));
            let error = ended.expect_err("a run with a panicking game succeeded");
            assert!(
                error.contains("game 3 panicked"),
                "{workers} workers: {error}"
            );
            assert!(
                error.contains("cannot be played"),
                "{workers} workers: {error}"
            );
        }
        let game = |number: u64, _: &Table| format!("game {number}");
        let (control, _) = run_with(&plan(3, 4, 8), usize::MAX, &game);
        assert_eq!(control, Ok(8), "the control");
    }

    #[test]
    fn a_game_on_a_search_thread_is_the_game_played_here() {
        let game = || {
            let start = Board::from_fen(cadence_core::START_FEN).expect("the start");
            let tt = Table::new(HASH_MB).expect("a table");
            play(&mut Position::new(start), NODES, &tt)
        };
        let here = game();
        let there = thread::scope(|scope| {
            let spawned = spawn_search(scope, game);
            spawned.expect("spawns").join().expect("joins")
        });
        assert_eq!(there, here);
    }

    /// Game 0 is held until the others have started every game the window allows, and a little
    /// longer, so that a worker that ran past the window would show.
    #[test]
    fn holding_game_zero_back_keeps_every_worker_inside_the_window() {
        const AHEAD_HERE: u64 = 8;
        const GAMES: u64 = 64;
        let started = Mutex::new(Vec::new());
        let held = Mutex::new(Vec::new());
        let game = |number: u64, _: &Table| {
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
        let (ended, written) = run_with(&plan(3, AHEAD_HERE, GAMES), usize::MAX, &game);
        assert_eq!(ended, Ok(GAMES), "a run into memory");

        let mut held = held.into_inner().expect("a lock");
        held.sort_unstable();
        assert_eq!(
            held,
            (0..AHEAD_HERE).collect::<Vec<_>>(),
            "started while held"
        );
        let names: Vec<String> = (0..GAMES).map(|n| format!("game {n}")).collect();
        assert_eq!(written, names, "written in number order");
    }

    /// The workers are waiting for the next write when it fails, so the failure must release them
    /// or the run would never end.
    #[test]
    fn a_failed_write_ends_a_run_whose_workers_are_held() {
        let game = |number: u64, _: &Table| format!("game {number}");
        let (ended, written) = run_with(&plan(3, 2, 64), 1, &game);
        assert_eq!(ended, Err("no room".to_string()));
        assert_eq!(written, ["game 0"], "written past the failure");
    }
}
