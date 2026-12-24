// SPDX-License-Identifier: GPL-3.0-or-later

//! The node count must be a function of the code alone: single thread, fixed depth, a fixed table
//! cleared between positions, the list and depth compiled in, and no clock on a decision path.

use std::io::Write;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use cadence_core::Move;
use cadence_core::position::Board;
use cadence_nnue::AnyNetwork;

use crate::position::Position;
use crate::search::search_thread;
use crate::search::{Limits, Search};
use crate::transposition_table::Table;
use crate::tune::Tunables;

/// What the STC preset passes.
pub const HASH_MB: usize = 16;

/// The SPRT harness scales every time control by the speed it measures from this run, so a short
/// window reads low and hands the other side a longer clock. Changing this changes the detector.
pub const DEPTH: u32 = 13;

/// One FEN per line, `#` for comments.
pub const POSITIONS: &str = include_str!("../bench_positions.txt");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub fen: String,
    pub best: Move,
    pub nodes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub lines: Vec<Line>,
    pub nodes: u64,
    pub millis: u64,
}

#[must_use]
pub fn positions() -> Vec<&'static str> {
    POSITIONS
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect()
}

/// # Panics
///
/// If a checked-in position does not parse, a table of [`HASH_MB`] mebibytes cannot be
/// allocated, or the bench's search thread cannot be started.
#[must_use]
pub fn bench() -> Report {
    on_search_stack(|| search_positions(shipped_net().as_ref(), None))
}

/// The bench's positions scored by the shipped net under `tunables`, so a gate can hold one set's
/// count apart from the shipped set's. No command prints it.
///
/// # Panics
///
/// As [`bench`].
#[must_use]
pub fn under(tunables: Tunables) -> Report {
    on_search_stack(move || search_positions(shipped_net().as_ref(), Some(tunables)))
}

/// The same positions with no net, so the handcrafted evaluation scores them and its frozen set
/// decides. No command prints it: a test holds it to the count the handcrafted search last shipped.
///
/// # Panics
///
/// As [`bench`].
#[must_use]
pub fn handcrafted() -> Report {
    on_search_stack(|| search_positions(None, None))
}

/// The search recurses a frame a ply, so it gets the search threads' stack and not the caller's.
fn on_search_stack(work: impl FnOnce() -> Report + Send) -> Report {
    std::thread::scope(|scope| {
        #[expect(clippy::expect_used, reason = "no thread, no bench to report")]
        let thread = search_thread()
            .spawn_scoped(scope, work)
            .expect("the bench's search thread");
        match thread.join() {
            Ok(report) => report,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}

/// The net the build ships, which scores the bench as it scores a game. A refused one panics,
/// since a count from another evaluation would detect nothing.
fn shipped_net() -> Option<AnyNetwork> {
    crate::position::shipped_net().unwrap_or_else(|e| panic!("the net this build ships: {e}"))
}

fn search_positions(net: Option<&AnyNetwork>, tunables: Option<Tunables>) -> Report {
    let start = Instant::now();
    let stop = AtomicBool::new(false);
    #[expect(clippy::expect_used, reason = "sixteen mebibytes")]
    let tt = Table::new(HASH_MB).expect("a bench-sized transposition table");
    let mut lines = Vec::new();
    let mut nodes = 0;
    for fen in positions() {
        // The seam: nothing an earlier position learned reaches this one.
        tt.clear();
        let board = Board::from_fen(fen).unwrap_or_else(|e| panic!("bench position {fen}: {e:?}"));
        let mut pos = Position::scored_by(board, net.cloned());
        let mut search = Search::new(&stop, &tt);
        if let Some(tunables) = tunables {
            search.set_tunables(tunables);
        }
        search.set_limits(Limits::depth(DEPTH));
        let best = search.run(&mut pos, &mut std::io::sink());
        nodes += search.nodes();
        lines.push(Line {
            fen: fen.to_string(),
            best,
            nodes: search.nodes(),
        });
    }
    let millis = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    Report {
        lines,
        nodes,
        millis,
    }
}

/// The summary's last line is `<nodes> nodes <nps> nps`. Takes no arguments, by design.
pub fn run(args: &[String]) -> ExitCode {
    if !args.is_empty() {
        eprintln!(
            "cadence bench takes no arguments: the position set and the depth are fixed in the repository"
        );
        return ExitCode::from(2);
    }
    match write_report(&bench()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("cadence bench: writing the output: {e}");
            ExitCode::FAILURE
        }
    }
}

fn write_report(report: &Report) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    for (i, line) in report.lines.iter().enumerate() {
        writeln!(
            out,
            "{:>2} {:>10} nodes  {:<6} {}",
            i + 1,
            line.nodes,
            line.best.to_uci_chess960(),
            line.fen
        )?;
    }
    let nps = report.nodes * 1000 / report.millis.max(1);
    writeln!(
        out,
        "depth {DEPTH}, hash {HASH_MB} MB, {} positions, {} ms",
        report.lines.len(),
        report.millis
    )?;
    writeln!(out, "{} nodes {nps} nps", report.nodes)?;
    out.flush()
}
