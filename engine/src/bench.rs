// SPDX-License-Identifier: GPL-3.0-or-later

//! The bench shows when a change alters the search, so its node count must depend on the code
//! alone. That needs one thread, a fixed depth, a table of fixed size cleared between positions,
//! the depth and the position list compiled in, and no decision that reads the clock.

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

/// The table size used in tests at the short time control. It is separate from the default `Hash`,
/// so that a change to that default cannot change the bench's count.
pub const HASH_MB: usize = 16;

/// `OpenBench`, which plays the test matches, sets their clocks from the speed this run measures,
/// and a run shorter than a couple of seconds measures too low. The depth must keep the run longer
/// than that, and a change to it changes the node count even when the search stays the same.
pub const DEPTH: u32 = 13;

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
/// If a position in the list does not parse, the net built into the engine is refused, a table of
/// [`HASH_MB`] mebibytes cannot be allocated, or the search thread cannot be started.
#[must_use]
pub fn bench() -> Report {
    on_search_stack(|| search_positions(shipped_net().as_ref(), None))
}

/// The bench with other search constants than the ones shipped. Only a test calls this.
///
/// # Panics
///
/// As [`bench`].
#[must_use]
pub fn under(tunables: Tunables) -> Report {
    on_search_stack(move || search_positions(shipped_net().as_ref(), Some(tunables)))
}

/// The bench with the handcrafted evaluation in place of the net, and so with the search constants
/// kept for it. Only a test calls this, to compare the count with `handcrafted-bench.txt`.
///
/// # Panics
///
/// As [`bench`], apart from the net.
#[must_use]
pub fn handcrafted() -> Report {
    on_search_stack(|| search_positions(None, None))
}

/// The search calls itself at least once for each ply, so it needs the large stack a search thread
/// gets rather than whatever stack the caller has.
fn on_search_stack(work: impl FnOnce() -> Report + Send) -> Report {
    std::thread::scope(|scope| {
        #[expect(
            clippy::expect_used,
            reason = "without the thread there is nothing to report"
        )]
        let thread = search_thread()
            .spawn_scoped(scope, work)
            .expect("the bench's search thread");
        match thread.join() {
            Ok(report) => report,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}

/// A refused net stops the bench, because a count made with another evaluation would say nothing
/// about the search a game uses.
fn shipped_net() -> Option<AnyNetwork> {
    crate::position::shipped_net().unwrap_or_else(|e| panic!("the net this build ships: {e}"))
}

fn search_positions(net: Option<&AnyNetwork>, tunables: Option<Tunables>) -> Report {
    let start = Instant::now();
    let stop = AtomicBool::new(false);
    #[expect(
        clippy::expect_used,
        reason = "any machine that runs the engine has this much"
    )]
    let tt = Table::new(HASH_MB).expect("a bench-sized transposition table");
    let mut lines = Vec::new();
    let mut nodes = 0;
    for fen in positions() {
        // Nothing learned from one position may reach the next, or the count would depend on their
        // order.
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

/// The last line printed must be `<nodes> nodes <nps> nps`, because CI and `OpenBench` read it.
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
