// SPDX-License-Identifier: GPL-3.0-or-later

//! Syzygy tables, probed through `shakmaty-syzygy` on a copy of the board in that crate's types.
//! Nothing is loaded until a path is set, so a search without one is the search it always was.

mod files;
mod rank;

use std::collections::BTreeSet;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use cadence_core::position::Board;
use cadence_core::{Colour, Move, PieceType, generate_legal};
use shakmaty::{CastlingMode, Chess, FromSetup as _};
use shakmaty_syzygy::filesystem::Filesystem;
use shakmaty_syzygy::{AmbiguousWdl, Metric, SyzygyError, Tablebase};

use crate::sync::lock;
use files::OpenOnce;
pub use rank::{Rank, Ranked};

/// The largest tables published, so the highest `SyzygyProbeLimit` that means anything.
pub const MAX_PROBE_LIMIT: usize = 7;

/// From the side to move's point of view, a cursed win and a blessed loss read as the draws the
/// fifty-move rule makes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wdl {
    Loss,
    Draw,
    Win,
}

/// The most table files a set holds open at once, below the 256 a process may open by default on
/// macOS; past it, the file read longest ago is closed and opened again when next read.
pub const OPEN_FILES: usize = 128;

/// Names a table a probe failed on, the line given whole.
type Notify = Box<dyn Fn(&str) + Send + Sync>;

/// One set, shared by every search thread a `go` starts.
pub struct Tables {
    tablebase: Tablebase<Chess>,
    filesystem: Arc<OpenOnce>,
    files: usize,
    /// The smaller of the limit and the largest table added; zero turns probing off.
    cardinality: usize,
    hits: AtomicU64,
    failures: AtomicU64,
    /// The tables a probe has failed on, each named once.
    named: Mutex<BTreeSet<String>>,
    /// Where a failed table is named, nowhere until a caller gives one.
    notify: Option<Notify>,
}

impl Tables {
    /// Every directory in `paths`, separated as UCI separates them: `;` on Windows and `:`
    /// elsewhere. A directory or a file that cannot be read is named in the second value and the
    /// rest are kept.
    #[must_use]
    pub fn load(paths: &str, limit: usize) -> (Tables, Vec<String>) {
        Tables::load_with_open_limit(paths, limit, OPEN_FILES)
    }

    /// The same, holding at most `open_files` table files open at once.
    #[must_use]
    pub fn load_with_open_limit(
        paths: &str,
        limit: usize,
        open_files: usize,
    ) -> (Tables, Vec<String>) {
        let separator = if cfg!(windows) { ';' } else { ':' };
        let filesystem = Arc::new(OpenOnce::new(open_files));
        let mut tablebase = Tablebase::with_filesystem(filesystem.clone());
        let mut files = 0;
        let mut problems = Vec::new();
        for dir in paths
            .split(separator)
            .map(str::trim)
            .filter(|d| !d.is_empty())
        {
            // File by file, since the crate's own scan of a directory stops at its first bad file.
            let mut entries = match filesystem.read_dir(Path::new(dir)) {
                Ok(entries) => entries,
                Err(e) => {
                    problems.push(format!("{dir}: {e}"));
                    continue;
                }
            };
            entries.sort();
            for entry in entries {
                match tablebase.add_file(&entry) {
                    Ok(()) => files += 1,
                    Err(e) if e.kind() == io::ErrorKind::InvalidInput => {}
                    Err(e) => problems.push(format!("{}: {e}", entry.display())),
                }
            }
        }
        let cardinality = limit.min(tablebase.max_pieces());
        let tables = Tables {
            tablebase,
            filesystem,
            files,
            cardinality,
            hits: AtomicU64::new(0),
            failures: AtomicU64::new(0),
            named: Mutex::new(BTreeSet::new()),
            notify: None,
        };
        (tables, problems)
    }

    /// Each table a probe fails on is named through `notify`, once.
    pub fn notify_with(&mut self, notify: impl Fn(&str) + Send + Sync + 'static) {
        self.notify = Some(Box::new(notify));
    }

    #[must_use]
    pub fn files(&self) -> usize {
        self.files
    }

    /// The table files held open now.
    #[must_use]
    pub fn open_files(&self) -> usize {
        self.filesystem.pool.held()
    }

    #[must_use]
    pub fn cardinality(&self) -> usize {
        self.cardinality
    }

    /// Every probe answered since the last [`Tables::reset_hits`], by every thread.
    #[must_use]
    pub fn hits(&self) -> u64 {
        self.hits.load(Ordering::Relaxed)
    }

    /// A missing table, an unreadable file or a corrupt one: each is no result and nothing else.
    #[must_use]
    pub fn failures(&self) -> u64 {
        self.failures.load(Ordering::Relaxed)
    }

    /// At each `go`, so `tbhits` counts that search's probes.
    pub fn reset_hits(&self) {
        self.hits.store(0, Ordering::Relaxed);
    }

    /// No castling right and no more pieces than the cardinality: a position a table can hold.
    #[must_use]
    pub fn covers(&self, board: &Board) -> bool {
        board.castling_rights().is_empty() && board.occupied().count() as usize <= self.cardinality
    }

    /// As though the position followed a capture or a pawn move, which the fifty-move rule makes
    /// exact only where it did.
    #[must_use]
    pub fn probe_wdl(&self, board: &Board) -> Option<Wdl> {
        let wdl = self.answered(Tablebase::probe_wdl_after_zeroing, board)?;
        Some(match wdl {
            shakmaty_syzygy::Wdl::Win => Wdl::Win,
            shakmaty_syzygy::Wdl::Loss => Wdl::Loss,
            _ => Wdl::Draw,
        })
    }

    /// Distance to zeroing in plies, negative where the side to move loses; a rounded distance may be
    /// one ply longer than it reads.
    #[must_use]
    pub fn probe_dtz(&self, board: &Board) -> Option<i32> {
        let found = self.answered(Tablebase::probe_dtz, board)?;
        Some(found.ignore_rounding().0)
    }

    /// The side to move's own outcome under its fifty-move counter, where the tables prove it:
    /// `None` outside them, where a probe fails, or where a rounded distance leaves the counter's
    /// verdict open.
    #[must_use]
    pub fn proven(&self, board: &Board) -> Option<Wdl> {
        if !self.covers(board) {
            return None;
        }
        let outcome = self.probe_wdl(board)?;
        let counter = u32::from(board.halfmove_clock());
        // A counter run part-way can turn a win into a draw and never a draw into anything else.
        if outcome == Wdl::Draw || counter == 0 {
            return Some(outcome);
        }
        // A rank is the side's that moved into the position, so it reads the other way round here.
        match Rank::from_distance(self.answered(Tablebase::probe_dtz, board)?, counter) {
            Rank::Win => Some(Wdl::Loss),
            Rank::Loss => Some(Wdl::Win),
            Rank::CursedWin | Rank::Draw | Rank::BlessedLoss => Some(Wdl::Draw),
            Rank::MaybeWin | Rank::MaybeLoss => None,
        }
    }

    /// The moves of `candidates`, or every legal move where it is empty, that a table ranks best,
    /// and of a win ranked by distance only the fastest to zeroing. `None` where the root is outside
    /// the tables or a probe fails.
    #[must_use]
    pub fn rank_root(&self, board: &mut Board, candidates: &[Move]) -> Option<Ranked> {
        self.rank_root_while(board, candidates, &|| true)
    }

    /// The same, asking `go_on` before each probe and giving up, `None`, once it says no. A probe
    /// already blocked in a read finishes that read first.
    #[must_use]
    pub fn rank_root_while(
        &self,
        board: &mut Board,
        candidates: &[Move],
        go_on: &dyn Fn() -> bool,
    ) -> Option<Ranked> {
        if !self.covers(board) {
            return None;
        }
        let moves: Vec<Move> = generate_legal(board)
            .iter()
            .filter(|m| candidates.is_empty() || candidates.contains(m))
            .collect();
        let (ranks, decided) = match self.ranks(board, &moves, true, go_on) {
            Ok(ranks) => (ranks, true),
            // Without a distance the ranking cannot settle the fifty-move rule, so the search keeps
            // probing.
            Err(Missing::Dtz) => (self.ranks(board, &moves, false, go_on).ok()?, false),
            Err(Missing::Other | Missing::Stopped) => return None,
        };
        let best = ranks.iter().map(|&(rank, _)| rank).max()?;
        // Every win kept brings zeroing nearer, so the search cannot spend the fifty-move counter
        // choosing among them.
        let fastest = ranks
            .iter()
            .filter(|&&(rank, _)| decided && rank == Rank::Win)
            .map(|&(_, plies)| plies)
            .min();
        let moves = moves
            .iter()
            .zip(&ranks)
            .filter(|&(_, &(rank, plies))| rank == best && fastest.is_none_or(|f| plies == f))
            .map(|(&m, _)| m)
            .collect();
        // A root at a zeroed counter is read exactly by the WDL files, where its quiet moves are not.
        let unsettled = matches!(best, Rank::MaybeWin | Rank::MaybeLoss) && go_on();
        let verdict = if unsettled && candidates.is_empty() && board.halfmove_clock() == 0 {
            self.answered(Tablebase::probe_wdl_after_zeroing, board)
                .map_or(best, |own| Rank::own(AmbiguousWdl::from(own)))
        } else {
            best
        };
        Some(Ranked {
            moves,
            best,
            verdict,
            decided,
        })
    }

    fn ranks(
        &self,
        board: &mut Board,
        moves: &[Move],
        dtz: bool,
        go_on: &dyn Fn() -> bool,
    ) -> Result<Vec<(Rank, u32)>, Missing> {
        let mut ranks = Vec::with_capacity(moves.len());
        for &m in moves {
            if !go_on() {
                return Err(Missing::Stopped);
            }
            board.make_move(m);
            let rank = self.rank_after(board, dtz);
            board.unmake_move(m);
            ranks.push(rank?);
        }
        Ok(ranks)
    }

    /// `board` is the position after the move, so its side to move is the one that did not play it.
    /// With the rank, the move's own distance to zeroing in plies, which the WDL files leave at 0.
    fn rank_after(&self, board: &Board, dtz: bool) -> Result<(Rank, u32), Missing> {
        if generate_legal(board).is_empty() {
            return Ok(if board.in_check() {
                (Rank::Win, 1)
            } else {
                (Rank::Draw, 0)
            });
        }
        if board.is_repetition() {
            return Ok((Rank::Draw, 0));
        }
        let pos = to_chess(board).ok_or(Missing::Other)?;
        let counter = u32::from(board.halfmove_clock());
        Ok(if dtz {
            let found = self.counted(self.tablebase.probe_dtz(&pos))?;
            // A capture or a pawn move zeroes the counter itself, so like a mate it is one ply from
            // zeroing whatever follows it.
            let plies = if counter == 0 {
                1
            } else {
                1 + found.ignore_rounding().0.unsigned_abs()
            };
            (Rank::from_distance(found, counter), plies)
        } else {
            let wdl = self.counted(self.tablebase.probe_wdl_after_zeroing(&pos))?;
            (Rank::from_outcome(wdl, counter), 0)
        })
    }

    /// Converted, probed and counted; a position the conversion refuses is no result.
    fn answered<T>(
        &self,
        probe: impl FnOnce(&Tablebase<Chess>, &Chess) -> Result<T, SyzygyError>,
        board: &Board,
    ) -> Option<T> {
        let pos = to_chess(board)?;
        self.counted(probe(&self.tablebase, &pos)).ok()
    }

    fn counted<T>(&self, result: Result<T, SyzygyError>) -> Result<T, Missing> {
        match result {
            Ok(value) => {
                self.hits.fetch_add(1, Ordering::Relaxed);
                Ok(value)
            }
            Err(e) => {
                self.failures.fetch_add(1, Ordering::Relaxed);
                self.name_once(&e);
                Err(match e {
                    SyzygyError::MissingTable {
                        metric: Metric::Dtz,
                        ..
                    } => Missing::Dtz,
                    _ => Missing::Other,
                })
            }
        }
    }

    /// An `info string` the first time a probe fails on a table, from whichever thread it was,
    /// through the writer every UCI line takes.
    fn name_once(&self, e: &SyzygyError) {
        let table = match e {
            SyzygyError::MissingTable { metric, material }
            | SyzygyError::ProbeFailed {
                metric, material, ..
            } => format!("{metric} {material}"),
            other => other.to_string(),
        };
        let mut named = lock(&self.named);
        if named.insert(table)
            && let Some(notify) = &self.notify
        {
            notify(&format!("Syzygy: {e}"));
        }
    }
}

/// Why a ranking stopped: a missing distance table falls back to the outcome alone.
enum Missing {
    Dtz,
    Other,
    /// The caller said not to go on.
    Stopped,
}

/// No castling rights: the caller has refused any position that keeps one. The crate validates
/// the rest, so an impossible position from a FEN is no result rather than a panic.
fn to_chess(board: &Board) -> Option<Chess> {
    let bits = |pt| shakmaty::Bitboard(board.by_type(pt).0);
    let by_role = shakmaty::ByRole {
        pawn: bits(PieceType::Pawn),
        knight: bits(PieceType::Knight),
        bishop: bits(PieceType::Bishop),
        rook: bits(PieceType::Rook),
        queen: bits(PieceType::Queen),
        king: bits(PieceType::King),
    };
    let by_color = shakmaty::ByColor {
        white: shakmaty::Bitboard(board.by_colour(Colour::White).0),
        black: shakmaty::Bitboard(board.by_colour(Colour::Black).0),
    };
    let mut setup = shakmaty::Setup::empty();
    setup.board = shakmaty::Board::try_from_bitboards(by_role, by_color).ok()?;
    setup.turn = match board.side_to_move() {
        Colour::White => shakmaty::Color::White,
        Colour::Black => shakmaty::Color::Black,
    };
    setup.ep_square = match board.ep_square() {
        Some(sq) => Some(shakmaty::Square::try_from(sq.index()).ok()?),
        None => None,
    };
    setup.halfmoves = u32::from(board.halfmove_clock());
    Chess::from_setup(setup, CastlingMode::Standard).ok()
}

#[cfg(test)]
mod tests {
    use cadence_core::FenStyle;
    use cadence_core::position::Board;

    use shakmaty::EnPassantMode;
    use shakmaty::fen::Fen;

    use super::to_chess;

    /// The move counter is left out: the conversion never carries it, since no table reads it.
    fn first_five(fen: &str) -> String {
        fen.split_whitespace().take(5).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn the_conversion_round_trips_both_colours_and_an_en_passant_square() {
        for fen in [
            "4k3/8/8/3pP3/8/8/8/4K3 w - d6 0 2",
            "4k3/8/8/8/3Pp3/8/8/4K3 b - d3 0 1",
            "8/8/8/3k4/8/8/8/K6Q b - - 37 60",
            "k7/8/1K6/8/8/8/7Q/8 w - - 0 1",
        ] {
            let board = Board::from_fen(fen).unwrap();
            let pos = to_chess(&board).unwrap_or_else(|| panic!("{fen}: refused"));
            let back = Fen::from_position(&pos, EnPassantMode::Always).to_string();
            assert_eq!(
                first_five(&back),
                first_five(&board.to_fen(FenStyle::XFen)),
                "{fen}"
            );
        }
    }

    /// The crate validates more than the FEN parser does: two knights cannot both have given the
    /// last check, and that position is no result rather than a panic.
    #[test]
    fn a_position_the_crate_refuses_is_no_result_and_no_panic() {
        let board = Board::from_fen("4k3/8/8/8/8/2n1n3/8/3K4 w - - 0 1").unwrap();
        assert!(to_chess(&board).is_none());
    }
}
