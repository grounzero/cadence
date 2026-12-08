// SPDX-License-Identifier: GPL-3.0-or-later

//! The `walk` subcommand: datagen's search along a line, move by move.

use std::io::{self, BufRead, BufWriter, Write};

use cadence_core::position::Board;
use cadence_core::{generate_legal, parse_uci};

use super::command::Failure;
use super::game::Switches;
use super::{HASH_MB, NODES, game};
use crate::position::Position;
use crate::search::search_thread;
use crate::tt::Table;

/// `walk`'s settings: datagen's node count, its switches off and the shipped net by default.
struct WalkArgs {
    nodes: u64,
    switches: Switches,
    handcrafted: bool,
}

fn walk_args(args: &[String]) -> Result<WalkArgs, String> {
    let mut out = WalkArgs {
        nodes: NODES,
        switches: Switches::default(),
        handcrafted: false,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--nodes" => {
                let v = it.next().ok_or("--nodes needs a count")?;
                out.nodes = v
                    .parse()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| format!("--nodes {v} is not a count above zero"))?;
            }
            "--stand-pat" => match it.next().map(String::as_str) {
                Some("fail-hard") => out.switches.stand_pat_fail_soft = false,
                Some("fail-soft") => out.switches.stand_pat_fail_soft = true,
                other => {
                    return Err(format!(
                        "--stand-pat {other:?} is not fail-hard or fail-soft"
                    ));
                }
            },
            "--margins" => match it.next().map(String::as_str) {
                Some("static") => out.switches.table_margins = false,
                Some("table") => out.switches.table_margins = true,
                other => return Err(format!("--margins {other:?} is not static or table")),
            },
            "--handcrafted" => out.handcrafted = true,
            other => return Err(format!("{other} is not a walk option")),
        }
    }
    Ok(out)
}

/// Each line read is a FEN, optionally followed by `moves` and the line's moves. Each search prints
/// `<line> <ply> <move> <score>`, the move king-takes-rook for castling and the score `none` where
/// the search finished no depth.
pub(super) fn walk_from_args(args: &[String]) -> Result<(), Failure> {
    let args = walk_args(args).map_err(Failure::Usage)?;
    // On a thread of datagen's own stack, as each game's searches run.
    search_thread()
        .name("walk".to_string())
        .spawn(move || walk_lines(&args))
        .map_err(|e| Failure::Work(format!("a thread: {e}")))?
        .join()
        .unwrap_or_else(|_| Err(Failure::Work("the walk's thread panicked".to_string())))
}

fn walk_lines(args: &WalkArgs) -> Result<(), Failure> {
    let net = if args.handcrafted {
        None
    } else {
        crate::position::shipped_net()
            .map_err(|e| Failure::Work(format!("the shipped net does not load: {e}")))?
    };
    let tt = Table::new(HASH_MB)
        .ok_or_else(|| Failure::Work(format!("a {HASH_MB} MB table could not be allocated")))?;
    let mut out = BufWriter::new(io::stdout().lock());
    for (n, line) in io::stdin().lock().lines().enumerate() {
        let line = line.map_err(|e| Failure::Work(format!("stdin: {e}")))?;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let number = n + 1;
        let (fen, moves) = match line.split_once(" moves") {
            Some((fen, moves)) => (fen.trim(), moves.split_whitespace().collect()),
            None => (line, Vec::new()),
        };
        let board =
            Board::from_fen(fen).map_err(|e| Failure::Work(format!("line {number}: {e:?}")))?;
        let mut replay =
            Board::from_fen(fen).map_err(|e| Failure::Work(format!("line {number}: {e:?}")))?;
        let mut line_moves = Vec::with_capacity(moves.len());
        for text in moves {
            let m = parse_uci(&generate_legal(&replay), text)
                .ok_or_else(|| Failure::Work(format!("line {number}: {text} is not legal")))?;
            replay.play(m);
            line_moves.push(m);
        }
        let mut position = Position::scored_by(board, net.clone());
        let found = game::walk(&mut position, &line_moves, args.nodes, &tt, args.switches);
        for (ply, (m, score)) in found.iter().enumerate() {
            let score = score.map_or_else(|| "none".to_string(), |s| s.to_string());
            writeln!(out, "{number} {ply} {} {score}", m.to_uci_chess960())
                .map_err(|e| Failure::Work(format!("stdout: {e}")))?;
        }
    }
    out.flush()
        .map_err(|e| Failure::Work(format!("stdout: {e}")))
}
