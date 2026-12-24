// SPDX-License-Identifier: GPL-3.0-or-later

//! The endgame tables, which hold the exact result of every position with few pieces, read through
//! the `shakmaty-syzygy` crate. Nothing is loaded until the user sets a path, so without one the
//! search is unaffected.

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

/// The largest tables published have seven pieces, so a higher `SyzygyProbeLimit` would mean
/// nothing.
pub const MAX_PROBE_LIMIT: usize = 7;

/// The result for the side to move. A win or a loss that the fifty-move rule turns into a draw
/// counts as a draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wdl {
    Loss,
    Draw,
    Win,
}

/// How many table files may be open at once, below the 256 that macOS lets a process open by
/// default. Past it, the file read longest ago is closed, and opened again when it is next read.
pub const OPEN_FILES: usize = 128;

/// Called with one whole line that names a table a probe failed on.
type Notify = Box<dyn Fn(&str) + Send + Sync>;

/// One set, shared by all the search threads.
pub struct Tables {
    tablebase: Tablebase<Chess>,
    filesystem: Arc<OpenOnce>,
    files: usize,
    /// The most pieces a position may have and still be looked up: the smaller of the user's limit
    /// and the largest table loaded. Zero turns the tables off.
    cardinality: usize,
    hits: AtomicU64,
    failures: AtomicU64,
    /// The tables already reported as failing, so that each is reported only once.
    named: Mutex<BTreeSet<String>>,
    /// `None` until a caller asks to be told of failing tables.
    notify: Option<Notify>,
}

impl Tables {
    /// `paths` lists directories separated as UCI asks, by `;` on Windows and by `:` elsewhere. The
    /// second value names each directory or file that could not be read, and the others are still
    /// used.
    #[must_use]
    pub fn load(paths: &str, limit: usize) -> (Tables, Vec<String>) {
        Tables::load_with_open_limit(paths, limit, OPEN_FILES)
    }

    /// As [`Tables::load`], with at most `open_files` table files open at once.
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
            // The files are added one by one, because the crate's own function for a whole
            // directory stops at the first bad file.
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

    /// `notify` is called once for each table that a probe fails on.
    pub fn notify_with(&mut self, notify: impl Fn(&str) + Send + Sync + 'static) {
        self.notify = Some(Box::new(notify));
    }

    #[must_use]
    pub fn files(&self) -> usize {
        self.files
    }

    #[must_use]
    pub fn open_files(&self) -> usize {
        self.filesystem.pool.held()
    }

    #[must_use]
    pub fn cardinality(&self) -> usize {
        self.cardinality
    }

    /// Probes answered since the last [`Tables::reset_hits`], by all threads together.
    #[must_use]
    pub fn hits(&self) -> u64 {
        self.hits.load(Ordering::Relaxed)
    }

    /// Probes that found their table missing, unreadable or corrupt. Such a probe gives no result,
    /// and the first one on each table is reported through `notify`.
    #[must_use]
    pub fn failures(&self) -> u64 {
        self.failures.load(Ordering::Relaxed)
    }

    /// Must be called at each `go`, so that the `tbhits` it prints counts only that search's
    /// probes.
    pub fn reset_hits(&self) {
        self.hits.store(0, Ordering::Relaxed);
    }

    /// Whether a loaded table could hold the position. The tables leave out every position where a
    /// side may still castle.
    #[must_use]
    pub fn covers(&self, board: &Board) -> bool {
        board.castling_rights().is_empty() && board.occupied().count() as usize <= self.cardinality
    }

    /// The answer assumes a fifty-move count of zero, so a win or a loss is exact only right after
    /// a capture or a pawn move. A draw is exact at any count.
    #[must_use]
    pub fn probe_wdl(&self, board: &Board) -> Option<Wdl> {
        let wdl = self.answered(Tablebase::probe_wdl_after_zeroing, board)?;
        Some(match wdl {
            shakmaty_syzygy::Wdl::Win => Wdl::Win,
            shakmaty_syzygy::Wdl::Loss => Wdl::Loss,
            _ => Wdl::Draw,
        })
    }

    /// The distance to zeroing (DTZ): how many plies until a capture or a pawn move sets the
    /// fifty-move count back to zero, negative when the side to move loses. Some tables round it,
    /// and then the true distance may be one ply more.
    #[must_use]
    pub fn probe_dtz(&self, board: &Board) -> Option<i32> {
        let found = self.answered(Tablebase::probe_dtz, board)?;
        Some(found.ignore_rounding().0)
    }

    /// The side to move's certain result, given the fifty-move count as it stands. `None` where the
    /// tables do not hold the position, where a probe fails, or where a rounded distance leaves
    /// open whether the fifty-move draw comes first.
    #[must_use]
    pub fn proven(&self, board: &Board) -> Option<Wdl> {
        if !self.covers(board) {
            return None;
        }
        let outcome = self.probe_wdl(board)?;
        let counter = u32::from(board.halfmove_clock());
        // The fifty-move count can turn a win or a loss into a draw, but never a draw into anything
        // else.
        if outcome == Wdl::Draw || counter == 0 {
            return Some(outcome);
        }
        // A `Rank` is for the side that moved into the position, so it is turned round here.
        match Rank::from_distance(self.answered(Tablebase::probe_dtz, board)?, counter) {
            Rank::Win => Some(Wdl::Loss),
            Rank::Loss => Some(Wdl::Win),
            Rank::CursedWin | Rank::Draw | Rank::BlessedLoss => Some(Wdl::Draw),
            Rank::MaybeWin | Rank::MaybeLoss => None,
        }
    }

    /// Picks from `candidates`, or from every legal move when that is empty, the moves with the
    /// best result and, when they win for certain, only those that reach a capture or a pawn move
    /// soonest. `None` where the tables do not hold the position or a probe fails.
    #[must_use]
    pub fn rank_root(&self, board: &mut Board, candidates: &[Move]) -> Option<Ranked> {
        self.rank_root_while(board, candidates, &|| true)
    }

    /// As [`Tables::rank_root`], but asks `go_on` before each probe and gives up with `None` if it
    /// returns false before every move is ranked. A probe that is already waiting for the disk
    /// finishes its read first.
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
            // Without the distance the fifty-move rule stays open, so the moves are ranked by
            // result alone and the search goes on asking the tables.
            Err(Missing::Dtz) => (self.ranks(board, &moves, false, go_on).ok()?, false),
            Err(Missing::Other | Missing::Stopped) => return None,
        };
        let best = ranks.iter().map(|&(rank, _)| rank).max()?;
        // Only the wins that reach a capture or a pawn move soonest are kept. Otherwise the search
        // could go back and forth between winning moves until the fifty-move draw.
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
        // When the root's own fifty-move count is zero, the table of results is exact for the root,
        // though not for the quiet moves out of it.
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

    /// `board` is the position after the move, so its side to move is the opponent of the side
    /// being ranked. The second value is the move's distance in plies to a capture or a pawn move,
    /// which means something only when `dtz` is true.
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
            // The move was itself a capture or a pawn move, so its distance is one ply, as for a
            // move that mates.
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

    /// `None` also when the crate refuses the position.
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

    /// Reports each failing table once, whichever thread met it first.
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

/// Why a ranking stopped. After a missing distance table, and only then, the moves can still be
/// ranked by result alone.
enum Missing {
    Dtz,
    Other,
    /// The caller's `go_on` returned false.
    Stopped,
}

/// Castling rights are not copied, so a position that still has one must be refused first, as
/// [`Tables::covers`] does. `None` when the crate finds the position impossible, as one from a FEN
/// may be.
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

    /// Leaves out the move number, which the conversion does not copy because no table needs it.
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

    /// The crate is stricter than the FEN parser: two knights cannot both have given the last
    /// check, so it refuses this position.
    #[test]
    fn a_position_the_crate_refuses_is_no_result_and_no_panic() {
        let board = Board::from_fen("4k3/8/8/8/8/2n1n3/8/3K4 w - - 0 1").unwrap();
        assert!(to_chess(&board).is_none());
    }
}
