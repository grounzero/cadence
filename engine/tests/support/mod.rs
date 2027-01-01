// SPDX-License-Identifier: GPL-3.0-or-later

//! Helpers for the engine's integration tests. Positions come from the fixture file that `core`'s
//! tests also read, through a small parser of its own.

// Each test binary uses a different part of this module, and the rest would be reported as unused.
#![allow(dead_code)]

#[path = "../../../core/tests/support/random.rs"]
mod random;

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub use random::Rng;

pub const FIXTURE: &str = include_str!("../../../tests/fixtures/perft-corpus.txt");

/// Only kings and pawns, with no promotion possible inside six plies, so the null move is always
/// refused (`tests/pruning.rs`). One side is far ahead, so the evaluation is high enough that the
/// missing pieces are what refuse it.
pub const PAWN_ENDGAMES: [&str; 2] = [
    "4k3/pppp4/8/8/8/8/PPPPPPPP/4K3 w - - 0 1",
    "4k3/pppppppp/8/8/8/8/4PPPP/4K3 b - - 0 1",
];

pub fn tsv(name: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut inside = false;
    for line in FIXTURE.lines() {
        if inside {
            if line.trim_start().starts_with("```") {
                break;
            }
            if !line.trim().is_empty() {
                rows.push(line.split('\t').map(|f| f.trim().to_string()).collect());
            }
        } else if line.trim() == format!("```tsv {name}") {
            inside = true;
        }
    }
    assert!(!rows.is_empty(), "no block named `{name}`");
    rows
}

/// The rows of the fixture's section 1 table read `| n | name | `fen` |`.
pub fn standard_fen(name: &str) -> String {
    for line in FIXTURE.lines() {
        let cells: Vec<&str> = line
            .trim()
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        if cells.len() == 3 && cells[1].eq_ignore_ascii_case(name) {
            return cells[2].trim_matches('`').to_string();
        }
    }
    panic!("no section 1 position named {name}");
}

/// The start position comes first.
pub fn standard_fens() -> Vec<String> {
    let mut out = Vec::new();
    for line in FIXTURE.lines() {
        let cells: Vec<&str> = line
            .trim()
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        if cells.len() == 3
            && cells[0].parse::<u32>().is_ok()
            && let Some(fen) = cells[2].strip_prefix('`').and_then(|f| f.strip_suffix('`'))
        {
            out.push(fen.to_string());
        }
    }
    assert!(!out.is_empty(), "no section 1 table");
    out
}

/// Twenty start positions of double Fischer random chess (DFRC): White's array number, Black's, and
/// the FEN.
pub fn dfrc_arrays() -> Vec<(u32, u32, String)> {
    tsv("dfrc-arrays")
        .into_iter()
        .map(|r| {
            (
                r[0].parse().expect("wid"),
                r[1].parse().expect("bid"),
                r[2].clone(),
            )
        })
        .collect()
}

pub fn castling_fens() -> Vec<String> {
    tsv("castling-legality")
        .into_iter()
        .map(|r| r[2].clone())
        .collect()
}

pub fn edge_case_fens() -> Vec<String> {
    tsv("edge-cases")
        .into_iter()
        .map(|r| r[0].clone())
        .collect()
}

pub fn corpus_fens() -> Vec<String> {
    let mut out = standard_fens();
    out.extend(dfrc_arrays().into_iter().map(|(_, _, fen)| fen));
    out.extend(castling_fens());
    out.extend(edge_case_fens());
    out
}

/// # Panics
///
/// If `fen` does not parse.
#[must_use]
pub fn position(fen: &str) -> cadence_engine::position::Position {
    cadence_engine::position::Position::new(
        cadence_core::position::Board::from_fen(fen).unwrap_or_else(|e| panic!("{fen}: {e:?}")),
    )
}

/// Scored by the net built into the engine, because only a search with a net asks the singular
/// question.
///
/// # Panics
///
/// If `fen` does not parse, or the net built into the engine is missing or refused.
#[must_use]
pub fn netted(fen: &str) -> cadence_engine::position::Position {
    static NET: std::sync::OnceLock<cadence_nnue::AnyNetwork> = std::sync::OnceLock::new();
    let net = NET.get_or_init(shipped_net).clone();
    cadence_engine::position::Position::with_net(position(fen).into_board(), net)
}

fn shipped_net() -> cadence_nnue::AnyNetwork {
    cadence_nnue::AnyNetwork::shipped(cadence_nnue::net::EMBEDDED)
        .expect("a shipped net")
        .expect("the shipped net loads")
}

#[must_use]
pub fn search<'a>(
    limits: cadence_engine::search::Limits,
    stop: &'a std::sync::atomic::AtomicBool,
    tt: &'a cadence_engine::transposition_table::Table,
) -> cadence_engine::search::Search<'a> {
    let mut search = cadence_engine::search::Search::new(stop, tt);
    search.set_limits(limits);
    search
}

pub fn limits(s: &str) -> cadence_engine::search::Limits {
    cadence_engine::search::Limits::parse(s.split_whitespace())
}

/// A new table for each search, so that a node count depends only on the position and the depth.
/// `tests/transposition_table.rs` keeps its own across searches.
///
/// # Panics
///
/// If the table cannot be allocated.
#[must_use]
pub fn table() -> cadence_engine::transposition_table::Table {
    cadence_engine::transposition_table::Table::new(
        cadence_engine::transposition_table::DEFAULT_HASH_MB,
    )
    .expect("a default-sized transposition table")
}

/// Compared whole where two searches must agree, so every field here is part of that check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Searched {
    pub best: Move,
    pub score: cadence_engine::score::Score,
    pub nodes: u64,
    pub depth: u32,
    pub pv: Vec<Move>,
}

#[must_use]
pub fn searched(
    board: &mut cadence_engine::position::Position,
    limits: cadence_engine::search::Limits,
) -> Searched {
    let stop = std::sync::atomic::AtomicBool::new(false);
    let tt = table();
    let mut sink = Vec::new();
    let mut s = search(limits, &stop, &tt);
    let best = s.run(board, &mut sink);
    Searched {
        best,
        score: s.reported_score(),
        nodes: s.nodes(),
        depth: s.completed_depth(),
        pv: s.pv().to_vec(),
    }
}

pub fn search_with(
    board: &mut cadence_engine::position::Position,
    depth: u32,
    tt: &cadence_engine::transposition_table::Table,
) -> (Move, cadence_engine::score::Score, u64) {
    let stop = std::sync::atomic::AtomicBool::new(false);
    let mut sink = Vec::new();
    let mut s = search(cadence_engine::search::Limits::depth(depth), &stop, tt);
    let best = s.run(board, &mut sink);
    (best, s.reported_score(), s.nodes())
}

/// # Panics
///
/// If `fen` does not parse.
#[must_use]
pub fn board(fen: &str) -> Board {
    Board::from_fen(fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"))
}

pub fn mv(board: &Board, uci: &str) -> Move {
    parse_uci(&generate_legal(board), uci)
        .unwrap_or_else(|| panic!("{uci} is not legal in {board:?}"))
}

/// A quiet middlegame with nothing en prise, where the same quiet moves come up at many nodes.
pub const MIDDLEGAME: &str = "2rq1rk1/pb2bppp/1pn1pn2/8/2BP4/2N1PN2/PPQ2PPP/2R2RK1 w - - 4 14";

/// The sixteenth position of the bench, so it was not picked to give a test the number it wants.
pub const HEDGEHOG: &str = "r2q1rk1/1b1nbppp/pp1ppn2/8/2PNP3/1PN1B3/P2QBPPP/R4RK1 w - - 0 13";

/// Named by its caller and this process, so that tests running at once do not share one. A copy
/// left behind by a run that crashed is removed first.
pub struct Scratch(std::path::PathBuf);

impl Scratch {
    /// # Panics
    ///
    /// If the directory cannot be created.
    #[must_use]
    pub fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("cadence-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        Scratch(dir)
    }
}

impl std::ops::Deref for Scratch {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}

impl AsRef<std::path::Path> for Scratch {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

impl AsRef<std::ffi::OsStr> for Scratch {
    fn as_ref(&self) -> &std::ffi::OsStr {
        self.0.as_os_str()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Long, because CI machines and debug builds are slow, and a process that hangs passes any limit.
pub const SUBPROCESS_TIMEOUT: Duration = Duration::from_mins(1);

/// For a search or a reply with no time limit of its own. Far longer than any search these tests
/// run, and shorter than the CI step's timeout, which a hang would otherwise wait for.
pub const REPLY_TIMEOUT: Duration = Duration::from_mins(5);

/// The binary cargo built for these tests, or the one `CADENCE_BIN` names, so that CI can run the
/// same tests against the release build.
pub fn binary() -> std::path::PathBuf {
    resolve(std::env::var_os("CADENCE_BIN"))
}

/// A name that is no file panics, so that a wrong path fails every test and does not fall back to
/// another binary.
pub fn resolve(named: Option<std::ffi::OsString>) -> std::path::PathBuf {
    let Some(named) = named else {
        return env!("CARGO_BIN_EXE_cadence").into();
    };
    let path = std::path::PathBuf::from(named);
    assert!(
        path.is_file(),
        "CADENCE_BIN names no file: {}",
        path.display()
    );
    path
}

/// Sends everything at once and waits for the process to exit. One that hangs is killed after
/// `SUBPROCESS_TIMEOUT`, because a test that hangs is worse than one that fails.
pub fn talk(input: &str) -> String {
    talk_bytes(input.as_bytes())
}

/// For input that is not valid UTF-8. The reply is read on another thread from the start, because
/// one larger than the pipe holds would otherwise block the child before it exits.
pub fn talk_bytes(input: &[u8]) -> String {
    use std::io::Read;
    let mut child = Command::new(binary())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn cadence");
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let reply = std::thread::spawn(move || {
        let mut out = Vec::new();
        stdout.read_to_end(&mut out).map(|_| out)
    });
    // The handle taken here is dropped at the end of the statement, which is how the child sees the
    // end of its input.
    child
        .stdin
        .take()
        .expect("stdin is piped")
        .write_all(input)
        .expect("write to cadence");
    let start = Instant::now();
    let status = loop {
        match child.try_wait().expect("poll cadence") {
            Some(status) => break status,
            None if start.elapsed() > SUBPROCESS_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("cadence did not exit within {SUBPROCESS_TIMEOUT:?} on input {input:?}");
            }
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    };
    let out = reply
        .join()
        .expect("the reading thread")
        .expect("read from cadence");
    assert!(status.success(), "exited with {status:?}");
    String::from_utf8(out).expect("stdout is UTF-8")
}

pub fn bestmove(out: &str) -> String {
    bestmoves(out)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("no bestmove line in {out:?}"))
}

pub fn bestmoves(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|l| l.strip_prefix("bestmove "))
        .map(|rest| rest.split_whitespace().next().unwrap_or("").to_string())
        .collect()
}

pub fn mirror_uci(uci: &str) -> String {
    uci.chars()
        .map(|c| match c {
            '1'..='8' => char::from(b'9' - (c as u8 - b'0')),
            other => other,
        })
        .collect()
}

/// Works on the FEN text, where swapping the sides is simple enough to trust, and in Shredder
/// style, which names a castling rook by its file. `tests/eval.rs` asserts that mirroring twice
/// gives the same position, because its counts rest on that.
pub fn mirror_fen(fen: &str) -> String {
    let fields: Vec<&str> = fen.split_whitespace().collect();
    assert!(fields.len() >= 4, "short FEN: {fen}");

    let placement: Vec<String> = fields[0]
        .split('/')
        .rev()
        .map(|rank| rank.chars().map(swap_case).collect())
        .collect();
    let stm = match fields[1] {
        "w" => "b",
        "b" => "w",
        other => panic!("side to move `{other}` in {fen}"),
    };
    let castling = if fields[2] == "-" {
        "-".to_string()
    } else {
        // White's letters go first again, as the board writes them.
        let swapped: Vec<char> = fields[2].chars().map(swap_case).collect();
        let mut out: String = swapped.iter().filter(|c| c.is_ascii_uppercase()).collect();
        out.extend(swapped.iter().filter(|c| c.is_ascii_lowercase()));
        out
    };
    let ep = if fields[3] == "-" {
        "-".to_string()
    } else {
        let mut chars = fields[3].chars();
        let file = chars.next().expect("ep file");
        let rank = match chars.next().expect("ep rank") {
            '3' => '6',
            '6' => '3',
            other => panic!("ep rank `{other}` in {fen}"),
        };
        format!("{file}{rank}")
    };
    let mut out = format!("{} {stm} {castling} {ep}", placement.join("/"));
    for f in &fields[4..] {
        out.push(' ');
        out.push_str(f);
    }
    out
}

fn swap_case(c: char) -> char {
    if c.is_ascii_uppercase() {
        c.to_ascii_lowercase()
    } else if c.is_ascii_lowercase() {
        c.to_ascii_uppercase()
    } else {
        c
    }
}

pub fn mirror(board: &cadence_core::Board) -> cadence_core::Board {
    let fen = board.to_fen(cadence_core::FenStyle::Shredder);
    let mirrored = mirror_fen(&fen);
    cadence_core::Board::from_fen(&mirrored)
        .unwrap_or_else(|e| panic!("mirror of {fen} is {mirrored}, rejected: {e:?}"))
}

/// Random walks from the start position do not reach endgames, so walks start from these as well.
pub const ENDGAME_FENS: &[&str] = &[
    "8/8/8/4k3/8/8/4P3/4K3 w - - 0 1",     // KPK
    "8/5k2/8/8/8/8/1PP5/1K6 w - - 0 1",    // KPPK
    "8/pp3k2/8/8/8/8/PP3K2/8 w - - 0 1",   // pawn ending, 2 v 2
    "8/8/3k4/8/8/3K4/8/4R3 w - - 0 1",     // KRK
    "8/8/8/3k4/8/8/8/4KQ2 w - - 0 1",      // KQK
    "8/8/8/3k4/8/8/8/2BNK3 w - - 0 1",     // KBNK
    "8/3k4/8/8/8/8/3P4/3K3r w - - 0 1",    // KPK v R
    "6k1/5ppp/8/8/8/8/5PPP/6K1 w - - 0 1", // symmetrical pawns
    "8/1k6/8/8/8/8/6K1/8 w - - 0 1",       // bare kings
    "8/8/4k3/8/3p4/8/3P4/4K3 b - - 0 1",   // blocked pawn, black to move
    "r6k/8/8/8/8/8/8/R6K w - - 0 1",       // rook ending, rooks only
    "8/8/8/8/8/2k5/8/1nK5 w - - 0 1",      // KNK (minor alone), white to move
];

/// For tests that must read a reply before they decide what to send, such as a game on a clock.
pub struct Engine {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    /// Filled by a thread that reads the pipe, because a read from the pipe itself cannot have a
    /// deadline.
    lines: std::sync::mpsc::Receiver<String>,
}

impl Engine {
    pub fn spawn() -> Engine {
        Engine::spawn_with(&[])
    }

    pub fn spawn_with(env: &[(&str, &str)]) -> Engine {
        let mut child = Command::new(binary())
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn cadence");
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = std::io::BufReader::new(child.stdout.take().expect("stdout is piped"));
        let (tx, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::BufRead;
            for line in stdout.lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Engine {
            child,
            stdin,
            lines,
        }
    }

    pub fn send(&mut self, line: &str) {
        writeln!(self.stdin, "{line}").expect("write to cadence");
        self.stdin.flush().expect("flush to cadence");
    }

    /// The matching line is the last one returned. Panics if the process ends first, or if no such
    /// line comes within `REPLY_TIMEOUT`.
    pub fn read_until(&mut self, prefix: &str) -> Vec<String> {
        use std::sync::mpsc::RecvTimeoutError;
        let start = Instant::now();
        let mut lines = Vec::new();
        loop {
            let left = REPLY_TIMEOUT.saturating_sub(start.elapsed());
            let line = match self.lines.recv_timeout(left) {
                Ok(line) => line,
                Err(RecvTimeoutError::Disconnected) => {
                    panic!("cadence ended before a line starting with {prefix:?}; saw {lines:?}")
                }
                Err(RecvTimeoutError::Timeout) => panic!(
                    "no line starting with {prefix:?} within {REPLY_TIMEOUT:?}; saw {lines:?}"
                ),
            };
            let line = line.trim_end().to_string();
            let done = line.starts_with(prefix);
            lines.push(line);
            if done {
                return lines;
            }
        }
    }

    /// Without this a timing test also measures the process starting. That can be enough to make a
    /// search that answers at once look as if it had used its time.
    pub fn sync(&mut self) -> Vec<String> {
        self.send("isready");
        self.read_until("readyok")
    }

    /// For a search that must run to its own limit: `talk` ends the input at once, which stops a
    /// running search.
    pub fn go(setup: &[&str], go_line: &str) -> Vec<String> {
        let mut e = Engine::spawn();
        for line in setup {
            e.send(line);
        }
        e.send(go_line);
        let lines = e.read_until("bestmove ");
        e.quit();
        lines
    }

    /// The timeout is needed because a panic in the test build ends only the search's thread. The
    /// engine then goes on reading commands and never answers.
    pub fn go_within(setup: &[&str], go_line: &str, timeout: Duration) -> (Duration, Vec<String>) {
        let setup: Vec<String> = setup.iter().map(|s| (*s).to_string()).collect();
        let line = go_line.to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut e = Engine::spawn();
            for l in &setup {
                e.send(l);
            }
            // Start-up is waited for first, so that the time measured is the search's alone. The
            // lines read here are kept, because what the setup prints comes before `readyok`.
            let mut lines = e.sync();
            lines.pop();
            let start = Instant::now();
            e.send(&line);
            lines.extend(e.read_until("bestmove "));
            if tx.send((start.elapsed(), lines)).is_ok() {
                e.quit();
            }
        });
        rx.recv_timeout(timeout)
            .unwrap_or_else(|_| panic!("no bestmove within {timeout:?} for `{go_line}`"))
    }

    /// For a test that sends a command while a search runs, which needs a timeout for the reason
    /// `go_within` does.
    pub fn within<T: Send + 'static>(
        timeout: Duration,
        body: impl FnOnce() -> T + Send + 'static,
    ) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(body());
        });
        rx.recv_timeout(timeout)
            .unwrap_or_else(|_| panic!("nothing within {timeout:?}"))
    }

    pub fn quit(mut self) {
        self.send("quit");
        let status = self.child.wait().expect("wait for cadence");
        assert!(status.success(), "exited with {status:?}");
    }
}

/// A test that panics leaves its engine running and holding the test's own stderr open. Killing one
/// that has already exited does no harm.
impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

use cadence_core::position::Board;
use cadence_core::{Colour, Move, PieceType, generate_legal, parse_uci};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The colour that gave mate.
    Mate(Colour),
    Stalemate,
    /// Three times in the game, since `is_repetition` counts as the rules do when no search moves
    /// are on the board.
    Repetition,
    FiftyMoves,
    InsufficientMaterial,
    /// The limit on plies, reached with the game still going.
    Cap,
}

/// `play_game` checks every move, so an illegal one fails the test with its name and does not
/// corrupt the board.
pub type Player<'a> = dyn FnMut(&mut cadence_engine::position::Position) -> Move + 'a;

pub fn play_game(
    fen: &str,
    white: &mut Player<'_>,
    black: &mut Player<'_>,
    cap: usize,
) -> (Outcome, Vec<Move>) {
    let mut board = cadence_engine::position::Position::new(
        Board::from_fen(fen).unwrap_or_else(|e| panic!("{fen}: {e:?}")),
    );
    let mut moves = Vec::new();
    loop {
        let legal = generate_legal(&board);
        if legal.is_empty() {
            let outcome = if board.in_check() {
                Outcome::Mate(board.side_to_move().flip())
            } else {
                Outcome::Stalemate
            };
            return (outcome, moves);
        }
        if board.is_repetition() {
            return (Outcome::Repetition, moves);
        }
        if board.halfmove_clock() >= 100 {
            return (Outcome::FiftyMoves, moves);
        }
        if insufficient_material(&board) {
            return (Outcome::InsufficientMaterial, moves);
        }
        if moves.len() >= cap {
            return (Outcome::Cap, moves);
        }
        let m = match board.side_to_move() {
            Colour::White => white(&mut board),
            Colour::Black => black(&mut board),
        };
        assert!(
            legal.contains(m),
            "illegal move {m:?} after {} plies from {fen}; legal {:?}",
            moves.len(),
            legal.as_slice()
        );
        assert_eq!(board.ply(), 0, "the player left search moves on the stack");
        board.play(m);
        moves.push(m);
    }
}

/// Narrower than the board's own rule, which also counts bishops that all stand on one colour.
pub fn insufficient_material(board: &Board) -> bool {
    let pawns = board.by_type(PieceType::Pawn).count();
    let majors = board.by_type(PieceType::Rook).count() + board.by_type(PieceType::Queen).count();
    let minors =
        board.by_type(PieceType::Knight).count() + board.by_type(PieceType::Bishop).count();
    pawns == 0 && majors == 0 && minors <= 1
}

pub fn random_mover(
    rng: &mut Rng,
) -> impl FnMut(&mut cadence_engine::position::Position) -> Move + '_ {
    move |board: &mut cadence_engine::position::Position| {
        let legal = generate_legal(board);
        legal.as_slice()[rng.below(legal.len())]
    }
}

/// The order the picker must reproduce, written as one plain sort: noisy moves that lose nothing,
/// the killers, losing promotions, quiet moves by their history, then losing captures. Ties keep
/// the order the moves were generated in.
pub fn sort_from(
    board: &cadence_core::position::Board,
    list: &mut cadence_core::MoveList,
    start: usize,
    killers: [cadence_core::Move; 2],
    tables: &cadence_engine::picker::Tables<'_>,
) {
    use cadence_engine::picker::noisy_key;
    use cadence_engine::static_exchange::see;
    const BAND: i32 = 1 << 16;
    const QUIET: i32 = -512;
    const KILLER: [i32; 2] = [-128, -129];
    const LOSING: i32 = 256;
    const LAST: i32 = 1024;
    let key = |m: cadence_core::Move| {
        if m.is_noisy() {
            let key = noisy_key(board, m);
            if see(board, m) >= 0 {
                key * BAND
            } else if m.promotion_piece().is_none() {
                (key - LAST) * BAND
            } else {
                (key - LOSING) * BAND
            }
        } else if m == killers[0] {
            KILLER[0] * BAND
        } else if m == killers[1] {
            KILLER[1] * BAND
        } else {
            // The piece and destination index is worked out here and not by the engine's own
            // function, so a fault in that one is not copied.
            let piece = board.piece_at(m.from_sq()).expect("a quiet move's mover");
            let column = piece.index() * 64 + m.to_sq().index();
            let continuation: i32 = tables
                .continuation
                .iter()
                .flatten()
                .map(|row| i32::from(row[column]))
                .sum();
            let butterfly = tables
                .butterfly
                .get(m.from_to())
                .map_or(0, |&v| i32::from(v));
            QUIET * BAND + butterfly + continuation
        }
    };
    let all = list.as_mut_slice();
    if start >= all.len() {
        return;
    }
    let moves = &mut all[start..];
    let mut keys = [0i32; cadence_core::MAX_MOVES];
    for (k, &m) in keys.iter_mut().zip(moves.iter()) {
        *k = key(m);
    }
    for i in 1..moves.len() {
        let (m, k) = (moves[i], keys[i]);
        let mut j = i;
        while j > 0 && keys[j - 1] < k {
            moves[j] = moves[j - 1];
            keys[j] = keys[j - 1];
            j -= 1;
        }
        moves[j] = m;
        keys[j] = k;
    }
}
