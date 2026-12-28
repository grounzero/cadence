// SPDX-License-Identifier: GPL-3.0-or-later

//! Perft counts every line of legal moves to a given depth, which checks the move generator against
//! known totals. The root moves are dealt out to threads that each have a board of their own, so
//! the total is the same for any number of threads.

use std::io::Write;
use std::process::ExitCode;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use cadence_core::castling::ci;
use cadence_core::position::Board;
use cadence_core::types::File;
use cadence_core::{CastleSide, Colour, MAX_PLY, generate_legal, perft, to_uci};

pub const USAGE: &str = "usage: cadence perft [--divide] [--threads N] <fen | startpos> <depth>";

const STARTPOS: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

/// The FEN is every word between the flags and the depth, so it needs no quotes on the command
/// line.
struct Args {
    divide: bool,
    threads: usize,
    fen: String,
    depth: u32,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut divide = false;
    let mut threads = std::thread::available_parallelism().map_or(1, usize::from);
    let mut rest: Vec<&str> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--divide" => divide = true,
            "--threads" => {
                let n = it.next().ok_or("--threads needs a number")?;
                threads = n
                    .parse()
                    .map_err(|_| format!("--threads: `{n}` is not a number"))?;
                if threads == 0 {
                    return Err("--threads must be at least 1".to_string());
                }
            }
            other => rest.push(other),
        }
    }
    let (depth, fen) = rest.split_last().ok_or("missing <depth>")?;
    let depth: u32 = depth
        .parse()
        .map_err(|_| format!("`{depth}` is not a depth"))?;
    if !usize::try_from(depth).is_ok_and(|d| d <= MAX_PLY) {
        return Err(format!("depth {depth} is deeper than {MAX_PLY} plies"));
    }
    if fen.is_empty() {
        return Err("missing <fen>".to_string());
    }
    let fen = if fen == ["startpos"] {
        STARTPOS.to_string()
    } else {
        fen.join(" ")
    };
    Ok(Args {
        divide,
        threads,
        fen,
        depth,
    })
}

pub fn run(args: &[String]) -> ExitCode {
    let args = match parse(args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("cadence perft: {e}");
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let root = match Board::from_fen(&args.fen) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("cadence perft: FEN rejected ({e:?}): {}", args.fen);
            return ExitCode::from(2);
        }
    };

    // The position is counted anyway, because someone typed it on purpose. That is safe, because no
    // move can take a king, and generating moves needs one on each side.
    if root.opponent_in_check() {
        eprintln!(
            "cadence perft: the side not to move is in check; no legal play reaches this position"
        );
    }

    let start = Instant::now();
    let mut rows = root_split(&root, &args.fen, args.depth, args.threads);
    let elapsed = start.elapsed();
    if args.divide {
        rows.sort();
    }
    match write_counts(&rows, args.divide, elapsed) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("cadence perft: writing the output: {e}");
            ExitCode::FAILURE
        }
    }
}

fn write_counts(rows: &[(String, u64)], divide: bool, elapsed: Duration) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    if divide {
        for (mv, n) in rows {
            writeln!(out, "{mv}: {n}")?;
        }
    }
    let nodes: u64 = rows.iter().map(|(_, n)| n).sum();
    let millis = elapsed.as_millis();
    #[allow(clippy::cast_precision_loss, reason = "the rate is only printed")]
    let nps = if millis == 0 {
        0
    } else {
        (nodes as f64 / elapsed.as_secs_f64()) as u64
    };
    writeln!(out, "nodes {nodes}")?;
    writeln!(out, "time {millis} ms")?;
    writeln!(out, "nps {nps}")?;
    out.flush()
}

fn root_split(root: &Board, fen: &str, depth: u32, threads: usize) -> Vec<(String, u64)> {
    if depth == 0 {
        return vec![("-".to_string(), 1)];
    }
    let legal = generate_legal(root);
    let chess960 = castles_as_chess960(root);
    let moves: Vec<_> = legal.iter().collect();
    let threads = threads.min(moves.len()).max(1);

    // Each thread takes the next move as soon as it is free, because some root moves have far more
    // lines below them than others.
    let next = Mutex::new(0usize);
    let results: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::with_capacity(moves.len()));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let mut board = Board::from_fen(fen).expect("the root FEN parsed once already");
                loop {
                    let i = {
                        let mut n = next.lock().expect("claim lock");
                        let i = *n;
                        *n += 1;
                        i
                    };
                    let Some(&m) = moves.get(i) else { break };
                    board.make_move(m);
                    let n = perft(&mut board, depth - 1);
                    board.unmake_move(m);
                    results
                        .lock()
                        .expect("results lock")
                        .push((to_uci(m, &legal, chess960), n));
                }
            });
        }
    });
    results.into_inner().expect("results lock")
}

/// Decides how castling is printed. In a standard position the king moves two squares, as a GUI
/// writes it, and where a king or rook starts elsewhere the king takes its own rook.
fn castles_as_chess960(board: &Board) -> bool {
    let layout = board.layout();
    for c in Colour::ALL {
        let king_on_e = layout.king_from[c.index()]
            .get()
            .is_some_and(|k| k.file() == File::E);
        for (s, file) in [(CastleSide::King, File::H), (CastleSide::Queen, File::A)] {
            let rook = layout.rook_from[ci(c, s)].get();
            if rook.is_some_and(|r| r.file() != file || !king_on_e) {
                return true;
            }
        }
    }
    false
}
