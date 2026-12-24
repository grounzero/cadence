// SPDX-License-Identifier: GPL-3.0-or-later

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread::JoinHandle;
use std::time::Instant;

use cadence_core::position::Board;
use cadence_core::{Colour, MAX_MOVES, START_FEN, generate_legal, parse_uci};
use cadence_nnue::AnyNetwork;
use cadence_nnue::net::EMBEDDED;

use crate::level;
use crate::search::{Learned, PonderHit};
use crate::syzygy::{self, Tables};
use crate::time;
use crate::transposition_table::{self, Table};
use crate::tune::{self, Tunables};

mod answer;
mod go;
mod line;
mod memory;
mod options;
pub(crate) mod say;
mod threads;

pub use line::{DISCARDED_HEAD_BYTES, Line, MAX_LINE_BYTES, read_line};

use say::say;

const ENGINE_NAME: &str = "Cadence";
/// Not the package's version, so that a build made away from a release tag names its commit.
const ENGINE_VERSION: &str = crate::version::VERSION;
const ENGINE_AUTHOR: &str = "grounzero";
const ENGINE_REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// The only count at which a search can be repeated exactly, and what `bench`, rating lists and
/// every strength test (SPRT) use.
pub const DEFAULT_THREADS: usize = 1;

/// Each thread reserves `SEARCH_STACK_BYTES` of stack, which for this many comes to sixteen
/// gibibytes.
pub const MAX_THREADS: usize = 1024;

/// Far more than any pipe, network or bridge between the engine and a GUI adds to a move.
pub const MAX_MOVE_OVERHEAD_MS: u64 = 5_000;

pub struct Session {
    /// Always at ply zero, with the game so far in its history, where repetitions are looked for.
    board: Board,
    /// Changes only how castling is written out, as both spellings are always accepted as input.
    chess960: bool,
    /// Kept from one move to the next. `forget` clears it and `Hash` replaces it.
    tt: Arc<Table>,
    /// One set of histories for each thread, kept and emptied with the table. They are lent to the
    /// search thread for a `go` and come back when it is joined, so this is empty while a search
    /// runs.
    learned: Vec<Learned>,
    multipv: usize,
    /// A switch of its own and not a special rating, so that no arithmetic on a rating can turn it
    /// on.
    limit_strength: bool,
    /// Read only where `limit_strength` is set, so its value alone changes nothing.
    elo: u32,
    /// Whether `bestmove` also names a move to ponder on. Off by default, because rating lists and
    /// strength tests play without pondering.
    ponder: bool,
    threads: usize,
    /// Used only by a search that a net scores, because the handcrafted evaluation's search has its
    /// own fixed set.
    tunables: Tunables,
    move_overhead: u64,
    /// `None` where no table is loaded, and then nothing is probed.
    tables: Option<Arc<Tables>>,
    syzygy_path: String,
    nnue: NetOptions,
    probe_limit: usize,
    /// May already have finished, and stays here until `stop_search` takes it. That joins the
    /// thread, unless it is held up, and then it is left to end by itself.
    search: Option<Running>,
    /// Why the last `position` command failed. Until a valid one clears this, every `go` answers
    /// `bestmove 0000` and searches nothing.
    refused: Option<String>,
    /// How many milliseconds of clock a move of this game loses beyond the engine's own thinking,
    /// worked out from the clocks that `go` gives. `ucinewgame` forgets it.
    lag: Option<u64>,
    /// The last move answered on the engine's own clock, from which the next `go` works out the
    /// lag.
    played: Option<Played>,
}

/// `clock` and `inc` are what the side that moved had when its clock started, and `spent` is how
/// long the engine took, all in milliseconds.
#[derive(Clone, Copy)]
struct Played {
    side: Colour,
    clock: u64,
    inc: u64,
    spent: u64,
}

/// A search on a clock that has not answered yet. `from` is when that clock started: at the `go`,
/// or at the `ponderhit` that turned a ponder into a move.
#[derive(Clone, Copy)]
struct Thinking {
    side: Colour,
    clock: u64,
    inc: u64,
    from: Instant,
    pondering: bool,
}

/// `on` is the option `Use NNUE` and `file` is the option `EvalFile`.
#[derive(Default)]
struct NetOptions {
    /// On by default only where the build ships a net. Any other build scores with the handcrafted
    /// evaluation until this is on and `EvalFile` has loaded a net.
    on: bool,
    file: String,
    /// The net `EvalFile` loaded, or the shipped net where it names no file or one that was
    /// refused.
    net: Option<AnyNetwork>,
    /// The SHA-256 of the bytes `net` came from, by which a change of net is noticed.
    key: Option<[u8; 32]>,
    /// `None` where the build ships no net, and an error where its loader refused the one it ships.
    shipped: Option<Result<Shipped, String>>,
}

/// The net and the SHA-256 of its bytes.
type Shipped = (AnyNetwork, [u8; 32]);

struct Running {
    stop: Arc<AtomicBool>,
    ponder_hit: Arc<PonderHit>,
    /// Returns the histories it was lent, and when it printed its `bestmove`.
    thread: JoinHandle<(Vec<Learned>, Instant)>,
    thinking: Option<Thinking>,
    answer: Arc<answer::Answer>,
    /// The longest a search may run after a `ponderhit`. The first one takes it, so that a second
    /// starts no other deadline.
    hit_hard: Option<std::time::Duration>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    /// # Panics
    ///
    /// If the default table cannot be allocated.
    #[must_use]
    pub fn new() -> Session {
        Session::shipping(EMBEDDED)
    }

    /// `net` holds the bytes of the net the build ships, empty where it ships none, and is passed
    /// in so that a test can ship another.
    fn shipping(net: &[u8]) -> Session {
        #[allow(clippy::expect_used, reason = "the default table is sixteen mebibytes")]
        let tt = Table::new(transposition_table::DEFAULT_HASH_MB)
            .expect("the default transposition table");
        Session {
            board: start_position(),
            chess960: false,
            tt: Arc::new(tt),
            learned: Vec::new(),
            multipv: 1,
            limit_strength: false,
            elo: level::MAX_ELO,
            ponder: false,
            threads: DEFAULT_THREADS,
            tunables: Tunables::DEFAULT,
            move_overhead: time::MOVE_OVERHEAD_MS,
            tables: None,
            syzygy_path: String::new(),
            nnue: NetOptions::shipping(net),
            probe_limit: syzygy::MAX_PROBE_LIMIT,
            search: None,
            refused: None,
            lag: None,
            played: None,
        }
    }

    #[must_use]
    pub fn board(&self) -> &Board {
        &self.board
    }

    #[must_use]
    pub fn chess960(&self) -> bool {
        self.chess960
    }

    #[must_use]
    pub fn threads(&self) -> usize {
        self.threads
    }

    #[must_use]
    pub fn tunables(&self) -> &Tunables {
        &self.tunables
    }

    #[must_use]
    pub fn tt(&self) -> &Table {
        &self.tt
    }

    /// For tests only.
    #[cfg(feature = "counters")]
    #[must_use]
    pub fn measured_lag(&self) -> Option<u64> {
        self.lag
    }

    /// Returns `false` on `quit`.
    pub fn handle_line(&mut self, line: &str) -> bool {
        // Some editors and pipes put a byte-order mark first, and it is not part of the command.
        let line = line.strip_prefix('\u{feff}').unwrap_or(line);
        // A GUI may put any amount of space between two words.
        let mut tokens = line.split_whitespace();
        let Some(command) = tokens.next() else {
            return true;
        };
        match command {
            "uci" => {
                say(format_args!("id name {ENGINE_NAME} {ENGINE_VERSION}"));
                say(format_args!("id author {ENGINE_AUTHOR}"));
                // A GUI offers Chess960 games only to an engine that declares this option.
                say(format_args!(
                    "option name UCI_Chess960 type check default false"
                ));
                // OpenBench sends 16 for its short tests and 64 for its long ones, so an engine
                // that declared this option and ignored it would be tested at the default size
                // without anyone being told.
                say(format_args!(
                    "option name Hash type spin default {} min {} max {}",
                    transposition_table::DEFAULT_HASH_MB,
                    transposition_table::MIN_HASH_MB,
                    transposition_table::MAX_HASH_MB
                ));
                say(format_args!(
                    "option name Threads type spin default {DEFAULT_THREADS} min 1 max {MAX_THREADS}"
                ));
                // No position has more moves than `MAX_MOVES`, and a root with fewer reports the
                // moves it has.
                say(format_args!(
                    "option name MultiPV type spin default 1 min 1 max {MAX_MOVES}"
                ));
                // `UCI_Elo` does nothing until this is on, so a GUI may send a rating without
                // changing how the engine plays.
                say(format_args!(
                    "option name UCI_LimitStrength type check default false"
                ));
                say(format_args!(
                    "option name UCI_Elo type spin default {} min {} max {}",
                    level::MAX_ELO,
                    level::MIN_ELO,
                    level::MAX_ELO
                ));
                // Off by default because rating lists play without pondering, which lets a side
                // think on the other side's time too.
                say(format_args!("option name Ponder type check default false"));
                say(format_args!(
                    "option name Move Overhead type spin default {} min 0 max {MAX_MOVE_OVERHEAD_MS}",
                    time::MOVE_OVERHEAD_MS
                ));
                say(format_args!("option name Clear Hash type button"));
                say(format_args!(
                    "option name Use NNUE type check default {}",
                    self.nnue.ships()
                ));
                say(format_args!(
                    "option name EvalFile type string default <empty>"
                ));
                say(format_args!(
                    "option name SyzygyPath type string default <empty>"
                ));
                say(format_args!(
                    "option name SyzygyProbeLimit type spin default {0} min 0 max {0}",
                    syzygy::MAX_PROBE_LIMIT
                ));
                say(format_args!(
                    "option name UCI_EngineAbout type string default {ENGINE_NAME} \
                     {ENGINE_VERSION} by {ENGINE_AUTHOR}, {ENGINE_REPOSITORY}"
                ));
                // These come from the table that `cadence spsa` prints, so a tuner's names are
                // always names declared here. Only a build made for tuning has any.
                for param in tune::offered() {
                    say(format_args!("{}", param.uci_option()));
                }
                // If the shipped net is refused the handcrafted evaluation scores instead, so the
                // GUI is told.
                if let Some(Err(e)) = &self.nnue.shipped {
                    say(format_args!(
                        "info string the net this build ships is refused: {e}"
                    ));
                }
                say(format_args!("uciok"));
            }
            "isready" => say(format_args!("readyok")),
            "setoption" => self.set_option(line),
            // The running search must answer for the position it was given before that position is
            // replaced.
            "position" => {
                self.stop_search();
                self.set_position(tokens);
            }
            "go" => self.go_unless_refused(tokens),
            // Both stop a running search. `ucinewgame` also empties the table and the histories,
            // because what they hold was learned in another game.
            "stop" => self.stop_search(),
            "ponderhit" => self.ponderhit(),
            "ucinewgame" => {
                self.forget();
                self.lag = None;
                self.played = None;
            }
            "quit" => return false,
            // The protocol says to ignore an unknown command.
            _ => {}
        }
        true
    }

    /// Takes a line longer than [`MAX_LINE_BYTES`], of which only `head` was kept. A `position`
    /// line counts as one that failed, so that no `go` searches the board an earlier line left.
    pub fn handle_discarded(&mut self, head: &str) {
        let head = head.strip_prefix('\u{feff}').unwrap_or(head);
        if head.split_whitespace().next() == Some("position") {
            self.stop_search();
            self.refuse(format!("the line was longer than {MAX_LINE_BYTES} bytes"));
        }
    }

    /// Must be called on `quit` and at the end of input, so that a running search still gives its
    /// answer.
    pub fn shutdown(&mut self) {
        self.stop_search();
    }

    /// The board is built again from the whole line every time, so nothing of an earlier line
    /// remains.
    fn set_position<'a>(&mut self, mut tokens: impl Iterator<Item = &'a str>) {
        let mut board = match tokens.next() {
            Some("startpos") => start_position(),
            Some("fen") => {
                let fen: Vec<&str> = tokens.by_ref().take_while(|t| *t != "moves").collect();
                match Board::from_fen(&fen.join(" ")) {
                    Ok(b) => b,
                    Err(e) => {
                        self.refuse(format!("FEN rejected ({e:?}): {}", fen.join(" ")));
                        return;
                    }
                }
            }
            other => {
                self.refuse(format!(
                    "expected startpos or fen, got {}",
                    other.unwrap_or("nothing")
                ));
                return;
            }
        };
        // After `startpos` the word `moves` is still to come, and after `fen` it has already been
        // taken.
        let mut tokens = tokens.skip_while(|t| *t == "moves");
        for tok in tokens.by_ref() {
            let legal = generate_legal(&board);
            let Some(m) = parse_uci(&legal, tok) else {
                // The board is kept as it was where the moves stopped, though no `go` searches it.
                self.board = board;
                self.refuse(format!("`{tok}` is not a legal move here"));
                return;
            };
            board.play(m);
        }
        // No legal game reaches this position, but it can be searched, so it is accepted and the
        // GUI is told.
        if board.opponent_in_check() {
            say(format_args!(
                "info string position: the side not to move is in check; \
                 no legal play reaches this position, searching it anyway"
            ));
        }
        self.board = board;
        self.refused = None;
    }

    /// The reason is said now, and again by every `go` until a valid `position` clears it.
    fn refuse(&mut self, why: String) {
        say(format_args!(
            "info string position: {why}; go answers 0000 until a valid position"
        ));
        self.refused = Some(why);
    }
}

/// Cannot fail, because `START_FEN` is a constant that the tests read too.
fn start_position() -> Board {
    #[allow(clippy::expect_used, reason = "a constant FEN")]
    Board::from_fen(START_FEN).expect("the start position parses")
}

pub fn run() -> ExitCode {
    // Printed before anything is read, so that running `cadence` with no input shows its version
    // and exits, which is the quickest check that a build works.
    say(format_args!(
        "{ENGINE_NAME} {ENGINE_VERSION} by {ENGINE_AUTHOR}"
    ));

    let mut session = Session::new();
    let mut stdin = std::io::stdin().lock();
    let mut raw = Vec::new();
    loop {
        // Lines are read as bytes, because `lines()` fails on one that is not UTF-8, and the
        // session would then end with a status of success and nothing to tell the GUI why.
        match read_line(&mut stdin, &mut raw, MAX_LINE_BYTES) {
            Ok(Line::Read) => {}
            Ok(Line::TooLong) => {
                say(format_args!(
                    "info string line discarded: longer than {MAX_LINE_BYTES} bytes"
                ));
                session.handle_discarded(&String::from_utf8_lossy(&raw));
                continue;
            }
            Ok(Line::End) | Err(_) => break,
        }
        let line = String::from_utf8_lossy(&raw);
        if !session.handle_line(&line) {
            break;
        }
    }
    session.shutdown();
    ExitCode::SUCCESS
}
