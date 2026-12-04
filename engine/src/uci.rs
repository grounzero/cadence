// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::BufRead;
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
use crate::tt::{self, Table};
use crate::tune::{self, Tunables};

mod answer;
mod go;
mod memory;
mod options;
pub(crate) mod say;

pub(crate) use go::SEARCH_STACK_BYTES;

use say::say;

/// The version half is `version::VERSION`, not the package version, so a build off a release tag
/// names its commit.
const ENGINE_NAME: &str = "Cadence";
const ENGINE_VERSION: &str = crate::version::VERSION;
const ENGINE_AUTHOR: &str = "grounzero";
const ENGINE_REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// The only value for which a search is reproducible, and what `bench`, rating lists and every SPRT
/// play.
pub const DEFAULT_THREADS: usize = 1;

/// Each reserves `SEARCH_STACK_BYTES` of stack, so the ceiling is a real resource claim.
pub const MAX_THREADS: usize = 1024;

/// Five seconds, far beyond any pipe or network a GUI or a bridge adds.
pub const MAX_MOVE_OVERHEAD_MS: u64 = 5_000;

pub struct Session {
    /// At ply zero, with the game history `position` replayed into it.
    board: Board,
    /// Output spelling only; both spellings are always accepted on input.
    chess960: bool,
    /// Kept across the game. `Hash` replaces it; `ucinewgame` clears it.
    tt: Arc<Table>,
    /// The histories, one set per thread, kept and emptied with the table. Lent to the search
    /// thread for a `go` and returned when it is joined, so it is empty while a search runs.
    learned: Vec<Learned>,
    multipv: usize,
    /// A boolean, not a sentinel rating, so no arithmetic on a rating can turn the feature on.
    limit_strength: bool,
    /// Read only where `limit_strength` is set, so its value alone reaches nothing.
    elo: u32,
    /// Decides whether `bestmove` offers a ponder move. Off by default, as every rating list and
    /// SPRT plays.
    ponder: bool,
    threads: usize,
    /// A net's set, handed to every search a `go` starts and to nothing else; the handcrafted
    /// evaluation's search reads its own, frozen.
    tunables: Tunables,
    move_overhead: u64,
    /// Loaded on `setoption` and handed to each search; `None` probes nothing.
    tables: Option<Arc<Tables>>,
    syzygy_path: String,
    nnue: NetOptions,
    probe_limit: usize,
    /// Until `stop`, `position`, the next `go`, or shutdown joins it; it may already have finished.
    search: Option<Running>,
    /// Why the last `position` command failed, until a valid one clears it; every `go` meanwhile
    /// answers `bestmove 0000` and searches nothing.
    refused: Option<String>,
    /// What a move of this game lost beyond the engine's own thinking, measured from the clocks
    /// `go` gives; `ucinewgame` forgets it.
    lag: Option<u64>,
    /// The last move answered on a clock of its own side, which the next `go` reads the lag from.
    played: Option<Played>,
}

/// A move answered on a clock: whose, what that clock and increment were, and how long the
/// engine took.
#[derive(Clone, Copy)]
struct Played {
    side: Colour,
    clock: u64,
    inc: u64,
    spent: u64,
}

/// A clocked search not yet answered, and when its side's clock started: at `go`, or at the
/// `ponderhit` that made a ponder a move.
#[derive(Clone, Copy)]
struct Thinking {
    side: Colour,
    clock: u64,
    inc: u64,
    from: Instant,
    pondering: bool,
}

/// `Use NNUE`, `EvalFile`, the net that file loaded and the net the build ships.
#[derive(Default)]
struct NetOptions {
    /// On by default only where the build ships a net, so a build without one scores every search
    /// with the handcrafted evaluation until it is set.
    on: bool,
    file: String,
    /// The shipped net until a file loads, and again once `EvalFile` is emptied or refuses a file.
    net: Option<AnyNetwork>,
    /// The SHA-256 of the bytes `net` came from, which tells one net from another.
    key: Option<[u8; 32]>,
    /// `None` where the build ships no net, else that net and its digest, or why it was refused.
    shipped: Option<Result<Shipped, String>>,
}

/// The net a build ships and the SHA-256 of its bytes.
type Shipped = (AnyNetwork, [u8; 32]);

struct Running {
    stop: Arc<AtomicBool>,
    ponder_hit: Arc<PonderHit>,
    /// The histories it was lent, and when it printed its `bestmove`.
    thread: JoinHandle<(Vec<Learned>, Instant)>,
    thinking: Option<Thinking>,
    answer: Arc<answer::Answer>,
    /// The hard budget a `ponderhit` brings, taken by the first one.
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

    /// A session whose build ships the net in `net`, which is empty where it ships none.
    fn shipping(net: &[u8]) -> Session {
        #[allow(clippy::expect_used, reason = "the default table is sixteen mebibytes")]
        let tt = Table::new(tt::DEFAULT_HASH_MB).expect("the default transposition table");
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
    pub fn multipv(&self) -> usize {
        self.multipv
    }

    #[must_use]
    pub fn ponder(&self) -> bool {
        self.ponder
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

    /// For the gates: the per-move lag this game has measured.
    #[cfg(feature = "counters")]
    #[must_use]
    pub fn measured_lag(&self) -> Option<u64> {
        self.lag
    }

    /// `false` on `quit`.
    pub fn handle_line(&mut self, line: &str) -> bool {
        // A byte-order mark some editors and pipes put first is not part of the command.
        let line = line.strip_prefix('\u{feff}').unwrap_or(line);
        // A GUI may send arbitrary spacing, so split on whitespace rather than trusting the line's
        // shape.
        let mut tokens = line.split_whitespace();
        let Some(command) = tokens.next() else {
            return true;
        };
        match command {
            "uci" => {
                say(format_args!("id name {ENGINE_NAME} {ENGINE_VERSION}"));
                say(format_args!("id author {ENGINE_AUTHOR}"));
                // A GUI offers a Chess960 game only to an engine that declares this one.
                say(format_args!(
                    "option name UCI_Chess960 type check default false"
                ));
                // Honoured, not only advertised: the OpenBench presets pass Hash=16 at STC and
                // Hash=64 at LTC, and an ignored option would have both sides play the default.
                say(format_args!(
                    "option name Hash type spin default {} min {} max {}",
                    tt::DEFAULT_HASH_MB,
                    tt::MIN_HASH_MB,
                    tt::MAX_HASH_MB
                ));
                // Helpers reach the primary only through the table. The default stays at one, which
                // every rating list and SPRT plays.
                say(format_args!(
                    "option name Threads type spin default {DEFAULT_THREADS} min 1 max {MAX_THREADS}"
                ));
                // The maximum is the longest move list the generator returns; a root with fewer
                // reports the moves it has.
                say(format_args!(
                    "option name MultiPV type spin default 1 min 1 max {MAX_MOVES}"
                ));
                // The number is inert without the boolean, so a GUI can send an opponent's rating
                // without changing how the engine plays.
                say(format_args!(
                    "option name UCI_LimitStrength type check default false"
                ));
                say(format_args!(
                    "option name UCI_Elo type spin default {} min {} max {}",
                    level::MAX_ELO,
                    level::MIN_ELO,
                    level::MAX_ELO
                ));
                // Off by default: pondering doubles one side's thinking, which is why every rating
                // list disables it.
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
                // From the table `cadence spsa` prints, so a tuner's names are the names declared
                // here, in a tune's build only.
                for param in tune::offered() {
                    say(format_args!("{}", param.uci_option()));
                }
                // A refused shipped net leaves the handcrafted evaluation scoring, so a GUI is told.
                if let Some(Err(e)) = &self.nnue.shipped {
                    say(format_args!(
                        "info string the net this build ships is refused: {e}"
                    ));
                }
                say(format_args!("uciok"));
            }
            "isready" => say(format_args!("readyok")),
            "setoption" => self.set_option(line),
            // The running search answers for the board it was given before that board is replaced.
            "position" => {
                self.stop_search();
                self.set_position(tokens);
            }
            "go" => self.go_unless_refused(tokens),
            // A running search is stopped either way. `ucinewgame` also empties the table: a
            // surviving entry is a score for a position reached by a different route.
            "stop" => self.stop_search(),
            "ponderhit" => self.ponderhit(),
            "ucinewgame" => {
                self.stop_search();
                self.tt.clear_with(self.threads);
                self.clear_learned();
                self.lag = None;
                self.played = None;
            }
            "quit" => return false,
            // Ignored, per the protocol.
            _ => {}
        }
        true
    }

    /// A line past [`MAX_LINE_BYTES`], of which `head` is the start: a `position` line fails as a
    /// position does, so no `go` searches the board an earlier line left.
    pub fn handle_discarded(&mut self, head: &str) {
        let head = head.strip_prefix('\u{feff}').unwrap_or(head);
        if head.split_whitespace().next() == Some("position") {
            self.stop_search();
            self.refuse(format!("the line was longer than {MAX_LINE_BYTES} bytes"));
        }
    }

    /// Called on `quit` and at end of input.
    pub fn shutdown(&mut self) {
        self.stop_search();
    }

    // --- position -----------------------------------------------------------

    /// Rebuilt from scratch every time, never appended to.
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
        // After `startpos` the `moves` keyword is still ahead; after `fen` the take_while consumed
        // it.
        let mut tokens = tokens.skip_while(|t| *t == "moves");
        for tok in tokens.by_ref() {
            let legal = generate_legal(&board);
            let Some(m) = parse_uci(&legal, tok) else {
                // The replay is kept where it stopped, though no `go` searches it.
                self.board = board;
                self.refuse(format!("`{tok}` is not a legal move here"));
                return;
            };
            board.play(m);
        }
        // Accepted, then named: it parses and replays, so it is searched, though no legal play
        // reaches it.
        if board.opponent_in_check() {
            say(format_args!(
                "info string position: the side not to move is in check; \
                 no legal play reaches this position, searching it anyway"
            ));
        }
        self.board = board;
        self.refused = None;
    }

    /// Named now, and again by every `go` until a valid `position` clears it.
    fn refuse(&mut self, why: String) {
        say(format_args!(
            "info string position: {why}; go answers 0000 until a valid position"
        ));
        self.refused = Some(why);
    }
}

/// `START_FEN` is pinned by the corpus, so this cannot fail.
fn start_position() -> Board {
    #[allow(clippy::expect_used, reason = "a constant FEN")]
    Board::from_fen(START_FEN).expect("the start position parses")
}

/// Longer lines are discarded unread, so a sender cannot grow the engine's memory without bound.
/// The newline is not counted.
pub const MAX_LINE_BYTES: usize = 1 << 20;

/// What a discarded line keeps of its start, enough for a byte-order mark and the command's name.
pub const DISCARDED_HEAD_BYTES: usize = 32;

/// What [`read_line`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    /// In the buffer, with its newline where it had one.
    Read,
    /// Past the cap, and read to its newline or the end of input with only its first
    /// `DISCARDED_HEAD_BYTES` after any leading blanks, or the cap where that is fewer, kept.
    TooLong,
    End,
}

/// One line into `line`, of which no more than `cap` bytes are ever kept.
///
/// # Errors
///
/// A read that fails, other than one interrupted, which is retried.
pub fn read_line(
    input: &mut impl BufRead,
    line: &mut Vec<u8>,
    cap: usize,
) -> std::io::Result<Line> {
    line.clear();
    let (mut read, mut over) = (false, false);
    loop {
        let chunk = match input.fill_buf() {
            Ok(chunk) => chunk,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if chunk.is_empty() {
            return Ok(match (read, over) {
                (false, _) => Line::End,
                (true, false) => Line::Read,
                (true, true) => Line::TooLong,
            });
        }
        read = true;
        let newline = chunk.iter().position(|&b| b == b'\n');
        let used = newline.map_or(chunk.len(), |i| i + 1);
        let head = DISCARDED_HEAD_BYTES.min(cap);
        if !over && line.len() + newline.unwrap_or(chunk.len()) > cap {
            over = true;
            let blanks = blank_prefix(line);
            line.drain(..blanks);
            line.truncate(head);
            line.shrink_to(head);
        }
        if !over {
            line.extend_from_slice(&chunk[..used]);
        } else if line.len() < head {
            let mut part = &chunk[..used];
            if line.is_empty() {
                part = &part[blank_prefix(part)..];
            }
            line.extend_from_slice(&part[..(head - line.len()).min(part.len())]);
        }
        input.consume(used);
        if newline.is_some() {
            return Ok(if over { Line::TooLong } else { Line::Read });
        }
    }
}

/// The byte-order mark and blanks a line starts with, which a discarded line's head skips, so
/// however many there are the head still holds the command's name.
fn blank_prefix(bytes: &[u8]) -> usize {
    let mark = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        3
    } else {
        0
    };
    mark + bytes[mark..]
        .iter()
        .take_while(|b| b.is_ascii_whitespace())
        .count()
}

#[must_use]
pub fn run() -> ExitCode {
    // With stdin at end of file, `cadence` prints the identity and exits: the cheapest smoke test
    // there is.
    say(format_args!(
        "{ENGINE_NAME} {ENGINE_VERSION} by {ENGINE_AUTHOR}"
    ));

    let mut session = Session::new();
    let mut stdin = std::io::stdin().lock();
    let mut raw = Vec::new();
    loop {
        // Bytes, not `lines()`: a line that is not UTF-8 would end the session silently, exit 0,
        // leaving a GUI a crash with nothing to attribute it to.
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
