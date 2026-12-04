// SPDX-License-Identifier: GPL-3.0-or-later

//! Games played on worker threads and written in number order, for both of datagen's writers.
//! Each game is a function of its number, so the order the workers finish in never reaches a file.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use super::{HASH_MB, panic_text, spawn_search};
use crate::tt::Table;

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
