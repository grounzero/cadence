// SPDX-License-Identifier: GPL-3.0-or-later

use std::marker::PhantomData;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::time::Instant;

use cadence_core::{Colour, MAX_MOVES, MAX_PLY, Move, MoveList};

use crate::continuation_history::{ContinuationHistory, Frame};
use crate::correction_history::CorrectionHistory;
use crate::eval::PawnCache;
use crate::history::History;
use crate::level;
use crate::picker::Slot;
use crate::position::Position;
use crate::score::{DRAW, Score};
use crate::sync::lock;
use crate::syzygy::{Rank, Tables};
pub use crate::time::Limits;

/// These three always come from the same completed iteration. A search stopped early may play
/// another move, but the score still belongs to this one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub mv: Move,
    pub score: Score,
    pub depth: u32,
}
use crate::time::{self, Budget};
use crate::transposition_table::{Bound, Table};
use crate::tune::{Tunable, Tunables};

mod counters;
mod depth;
mod evals;
mod expected;
mod learning;
mod limits;
mod node;
mod principal_variation;
mod pruning;
mod quiesce;
mod report;
mod root;
mod stop;

use counters::Stats;
pub use depth::{
    EXTEND_FEW, EXTEND_LEAD, REDUCTION_INDEX, REDUCTION_PLY, SINGULAR_OFF, asks_singular,
    checks_from_ahead, child_depth, counted, cut_node_reduction, extension, granted, headroom,
    history_reduction, iir_reduction, lmr_reduction, losing_capture, move_history, null_reduction,
    pv_reduction, reduced_depth, reduction, singular_admission, singular_beta, verification_depth,
};
#[cfg(debug_assertions)]
pub use expected::Call;
pub use expected::{Expected, Via};
pub(crate) use limits::KEYWORDS;
use principal_variation::PvTable;
pub use pruning::{
    futile_node, futility_margin, futility_skips, has_non_pawn_material, lmp_count, lmp_index,
    lmp_skips, margin_eval, pass_refused, probcut_bound, probcut_depth, reverse_futile,
    reverse_futility_margin,
};
pub use stop::PonderHit;

/// The search calls itself once for each ply and once more for each verification, and every call
/// holds a move list, so a deep line needs a large stack. 16 MiB leaves plenty of room at
/// `MAX_PLY`, even in an unoptimised build.
pub(crate) const SEARCH_STACK_BYTES: usize = 16 << 20;

/// Start every thread that searches from this: the platform's default stack may be too small for a
/// deep line.
pub(crate) fn search_thread() -> std::thread::Builder {
    std::thread::Builder::new().stack_size(SEARCH_STACK_BYTES)
}

/// Reading the clock at every node would slow the search, so it is read once in this many. It must
/// be a power of two, because the check is a bit mask.
const CLOCK_INTERVAL: u64 = 1024;

/// With several threads, each adds its nodes to the shared count once in this many, so `go nodes`
/// can overshoot by up to this many for each other thread. It must be a power of two, because the
/// check is a bit mask.
const NODE_PUBLISH_INTERVAL: u64 = 64;

/// By convention an engine names the move it is on only after a second, so that a fast search does
/// not flood the GUI.
pub const CURRMOVE_AFTER_MS: u64 = 1000;

/// This limits the iterations, not the plies. Extensions can take a line deeper, so both searches
/// also stop at `MAX_PLY` themselves.
const MAX_DEPTH: u32 = MAX_PLY as u32;
const _: () = assert!(MAX_DEPTH as usize == MAX_PLY);

#[must_use]
pub fn bound_for(best: Score, original_alpha: Score, beta: Score) -> Bound {
    if best >= beta {
        Bound::Lower
    } else if best > original_alpha {
        Bound::Exact
    } else {
        Bound::Upper
    }
}

/// The other moves keep their order, which settles ties when they are sorted.
#[must_use]
pub fn order_first(list: &mut MoveList, first: Move) -> bool {
    if first.is_null() {
        return false;
    }
    let moves = list.as_mut_slice();
    let Some(i) = moves.iter().position(|&m| m == first) else {
        return false;
    };
    moves[..=i].rotate_right(1);
    true
}

pub fn remember_killer(killers: &mut [Move; 2], m: Move) {
    if m.is_noisy() || killers[0] == m {
        return;
    }
    killers[1] = killers[0];
    killers[0] = m;
}

/// Each set of settings gets a compiled copy of the search of its own, so nothing here is checked
/// at every node. Only [`Play`] can be used outside data generation, so no other copy can end up
/// playing a game.
pub trait Settings: sealed::Sealed + Copy {
    /// When the static evaluation already beats beta in the quiescence search, return the
    /// evaluation rather than beta.
    const SOFT_STAND_PAT: bool;
    /// Let the pruning margins use the table's score instead of the static evaluation where its
    /// bound shows the evaluation to be too low or too high.
    const TABLE_MARGINS: bool;
    /// Search the table's move before generating the others, and out of check leave the quiet moves
    /// until they are reached. Only a test turns this off, to compare the two ways.
    const STORED_FIRST: bool = true;
    /// When a stop cuts an iteration short, play a root move that had already beaten the completed
    /// iteration's move. Only data generation turns this on.
    const KEEPS_LATER: bool = false;
    /// Where `KEEPS_LATER` stores what it needs. Play uses `()`, which takes no space, so the
    /// setting costs it nothing.
    type Kept: sealed::Keeps;
}

/// `bench` uses this too, so what it measures is the search that plays.
#[derive(Clone, Copy, Debug, Default)]
pub struct Play;

impl sealed::Sealed for Play {}

impl Settings for Play {
    const SOFT_STAND_PAT: bool = false;
    const TABLE_MARGINS: bool = false;
    type Kept = ();
}

/// Lets a test check that searching the table's move early and the quiet moves late changes
/// nothing: here every move is made at once, and the move loop searches them all.
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct StoredInLoop;

#[cfg(test)]
impl sealed::Sealed for StoredInLoop {}

#[cfg(test)]
impl Settings for StoredInLoop {
    const SOFT_STAND_PAT: bool = false;
    const TABLE_MARGINS: bool = false;
    const STORED_FIRST: bool = false;
    type Kept = ();
}

/// Stops any other crate from implementing [`Settings`].
pub(crate) mod sealed {
    use cadence_core::Move;

    use crate::score::Score;

    pub trait Sealed {}

    pub trait Keeps: Default {
        fn evidence(&mut self) -> Option<&mut Evidence>;
    }

    impl Keeps for () {
        fn evidence(&mut self) -> Option<&mut Evidence> {
            None
        }
    }

    /// What an iteration had found when it was stopped. It must be cleared when an iteration
    /// starts, and `failed_high` also when a window fails low or a new search of that move
    /// finishes, or it would describe the wrong search.
    #[derive(Default)]
    pub struct Evidence {
        /// The move, its bound and its line.
        pub(in crate::search) failed_high: Option<(Move, Score, Vec<Move>)>,
        /// Alpha when the search stopped, and the move being searched again with an open window
        /// because it had just beaten alpha.
        pub(in crate::search) cut: Option<(Score, Option<Move>)>,
    }

    impl Keeps for Evidence {
        fn evidence(&mut self) -> Option<&mut Evidence> {
            Some(self)
        }
    }
}

/// Each thread has its own, and threads share only what the references below point to.
pub struct Search<'a, S: Settings = Play> {
    limits: Limits,
    stop: &'a AtomicBool,
    /// A `ponderhit` arrives while the search is running, so it comes through this and not as new
    /// limits.
    ponder_hit: Option<&'a PonderHit>,
    tt: &'a Table,
    /// Never set by `bench` or by the games of data generation, whose results must not depend on
    /// the tablebases a machine has.
    tables: Option<&'a Tables>,
    /// `None` when the tablebases already settled the result at the root, so nothing below it needs
    /// to ask them.
    probing: Option<&'a Tables>,
    /// The tablebases' answer at the root, reported in place of the search's own score.
    root_rank: Option<Rank>,
    /// Holds the best move so far, so the session can still answer if this thread is held up past
    /// its time.
    standing: Option<&'a Mutex<Move>>,
    /// Only changes how castling is written in `info` lines.
    chess960: bool,
    /// The set in use: [`Tunables::HCE`] with the handcrafted evaluation, `given` with a net.
    tunables: Tunables,
    /// Stays at [`Tunables::DEFAULT`] unless a UCI option changes it.
    given: Tunables,
    /// A test sets this to zero to compare with a search that has no table, where every node would
    /// otherwise be shortened.
    iir_plies: u32,
    /// `None` with one thread, which keeps the node count exact for `bench`.
    shared_nodes: Option<(&'a [AtomicU64], usize)>,
    /// Each helper thread starts this many places further down the root moves, so that the threads
    /// do not all search the same thing. Measured to save 8 to 12 percent of the time to a given
    /// depth at 4 to 16 threads.
    worker_index: usize,
    clock: Clock,
    run: Run,
    table: PvTable,
    heuristics: Heuristics,
    /// The move picker's working space, one row for each ply. Allocated once, because clearing it
    /// at every node would cost time.
    slots: Box<[[Slot; MAX_MOVES]]>,
    /// Safe to keep between searches: every entry is checked before use, so an old one can only
    /// miss.
    pawns: PawnCache,
    /// No line is extended at twice this depth from the root or beyond. With the singular question
    /// on, no line takes more plies of extension in all than this depth.
    root_depth: u32,
    /// Building this takes a value of `S`, so only code that can make one gets that copy of the
    /// search.
    settings: PhantomData<S>,
    /// How many plies of extension the line has taken to reach each ply. It is one longer than the
    /// other arrays kept for each ply, because a move at the last ply writes its child's count.
    extensions: [u32; MAX_PLY + 1],
    /// The highest count in `extensions` that a line through each ply may reach. It limits a line
    /// only when the singular question is on, and then keeps the extensions below a node to the
    /// node's own depth, which [`depth::line_plies`] relies on.
    reach: [u32; MAX_PLY],
    /// The move left out while a node is searched again to find out whether that move is singular,
    /// or `Move::NULL`.
    excluded: [Move; MAX_PLY],
    /// How many of those second searches the current node is inside.
    verifying: u32,
    kept: S::Kept,
    /// Recorded with each call, so that a test can tell which move led to it.
    #[cfg(debug_assertions)]
    moved: [Move; MAX_PLY],
    /// `None` until a test asks for the record.
    #[cfg(debug_assertions)]
    calls: Option<Vec<Call>>,
    /// How the next call's kind of node was worked out, for that call's record.
    #[cfg(debug_assertions)]
    asked: Option<(Expected, Via)>,
    stats: Stats,
    multipv: usize,
    /// How many of those lines to print: a strength level searches more than the GUI asked for, to
    /// choose among them.
    shown: usize,
    /// The moves `go searchmoves` named; empty means every move.
    root_filter: Vec<Move>,
}

/// Keeps its own copy of the line, because the next search of the root overwrites the table's.
struct RootLine {
    mv: Move,
    score: Score,
    pv: Vec<Move>,
}

/// `begin` clears all of this, so a search that is used again starts exactly as a new one would.
/// The exception is a game's learned tables on loan, which have to last from move to move.
struct Heuristics {
    killers: [[Move; 2]; MAX_PLY],
    /// Kept on the heap, because `Search` is returned by value.
    history: History,
    conthist: ContinuationHistory,
    /// The move made at each ply of the current line, for the continuation history to look back on.
    frames: [Frame; MAX_PLY],
    corrhist: CorrectionHistory,
    /// `None` in check, where a static evaluation is not worth comparing with.
    evals: [Option<Score>; MAX_PLY],
    /// True while the learned tables are a game's own, through [`Search::with_learned`] or
    /// [`Search::swap_learned`], so `clear` must leave them alone.
    kept: bool,
}

impl Heuristics {
    fn new(learned: Learned) -> Self {
        Heuristics {
            killers: [[Move::NULL; 2]; MAX_PLY],
            history: learned.history,
            conthist: learned.conthist,
            frames: [None; MAX_PLY],
            corrhist: learned.corrhist,
            evals: [None; MAX_PLY],
            kept: false,
        }
    }

    fn clear(&mut self) {
        self.killers = [[Move::NULL; 2]; MAX_PLY];
        self.frames = [None; MAX_PLY];
        self.evals = [None; MAX_PLY];
        if !self.kept {
            self.history.clear();
            self.conthist.clear();
            self.corrhist.clear();
        }
    }
}

/// What one search learns that helps the next in the same game, one set for each thread. Clear it
/// whenever the transposition table is cleared, so that a new game starts as a freshly started
/// engine would.
pub struct Learned {
    history: History,
    conthist: ContinuationHistory,
    corrhist: CorrectionHistory,
}

impl Learned {
    #[must_use]
    pub fn new() -> Learned {
        Learned {
            history: History::new(),
            conthist: ContinuationHistory::new(),
            corrhist: CorrectionHistory::new(),
        }
    }

    pub fn clear(&mut self) {
        self.history.clear();
        self.conthist.clear();
        self.corrhist.clear();
    }

    /// Lets a test set a known correction.
    #[cfg(feature = "counters")]
    pub fn corrhist_mut(&mut self) -> &mut CorrectionHistory {
        &mut self.corrhist
    }
}

impl Default for Learned {
    fn default() -> Self {
        Self::new()
    }
}

/// Everything here must be cleared in `begin`, or one search would leak into the next.
struct Run {
    nodes: u64,
    /// The iteration that was cut short is thrown away, unless it is the first and there is nothing
    /// else to play.
    aborted: bool,
    completed_depth: u32,
    best: Move,
    score: Score,
    /// From the last completed iteration.
    pv: Vec<Move>,
    /// Only reported: no decision may depend on it.
    seldepth: usize,
    /// When each iteration ended, in milliseconds from the start and counting time spent pondering.
    /// Empty when there is no time limit.
    iterations: Vec<u64>,
    /// Each completed iteration's best move and score. The last entry is the search's verdict.
    roots: Vec<(Move, Score)>,
    /// How many moves the root searches, once `searchmoves` and the tablebases have removed some.
    root_count: usize,
    /// Best first, but only once the iteration has been accepted.
    lines: Vec<RootLine>,
    /// What a strength level chooses its move from. It is kept apart from `lines`, because an
    /// interrupted iteration leaves those incomplete.
    accepted: Vec<RootLine>,
    #[cfg(test)]
    trace: Vec<root::RootStep>,
}

impl Run {
    fn new() -> Self {
        Run {
            nodes: 0,
            aborted: false,
            completed_depth: 0,
            best: Move::NULL,
            score: DRAW,
            pv: Vec::with_capacity(MAX_PLY),
            seldepth: 0,
            iterations: Vec::new(),
            roots: Vec::new(),
            root_count: 0,
            lines: Vec::new(),
            accepted: Vec::new(),
            #[cfg(test)]
            trace: Vec::new(),
        }
    }

    fn clear(&mut self) {
        self.nodes = 0;
        self.aborted = false;
        self.completed_depth = 0;
        self.best = Move::NULL;
        self.score = DRAW;
        self.pv.clear();
        self.seldepth = 0;
        self.iterations.clear();
        self.roots.clear();
        self.root_count = 0;
        self.lines.clear();
        self.accepted.clear();
        #[cfg(test)]
        self.trace.clear();
    }
}

struct Clock {
    start: Instant,
    /// The `time` printed in `info` lines counts from here, pondering included, so that it covers
    /// the same search as `nodes`.
    reported_from: Instant,
    /// When the `go` command was read, so that time spent before the search starts is counted too.
    origin: Option<Instant>,
    /// `None` means no time limit, so the clock cannot end the search. It is still read for what is
    /// printed and, while pondering, to note when each iteration ends, which a `ponderhit` then
    /// judges.
    budget: Option<Budget>,
    /// Whether the search is pondering now; `limits.ponder` only says how it started.
    pondering: bool,
    /// Worked out at the start, because no board is at hand when the `ponderhit` is dealt with.
    budget_on_hit: Option<Budget>,
    /// How long the search pondered before the `ponderhit`, in milliseconds. Both deadlines move
    /// later by this much.
    hit_at: u64,
}

impl Clock {
    fn new() -> Self {
        let now = Instant::now();
        Clock {
            start: now,
            reported_from: now,
            origin: None,
            budget: None,
            pondering: false,
            budget_on_hit: None,
            hit_at: 0,
        }
    }

    fn begin(&mut self, limits: &Limits, us: Colour) {
        self.start = self.origin.take().unwrap_or_else(Instant::now);
        self.reported_from = self.start;
        self.pondering = limits.ponder;
        self.hit_at = 0;
        self.budget = if limits.infinite {
            None
        } else {
            time::budget(limits, us)
        };
        self.budget_on_hit = time::hit_budget(limits, us);
    }
}

impl<'a> Search<'a> {
    #[must_use]
    pub fn new(stop: &'a AtomicBool, tt: &'a Table) -> Search<'a> {
        Search::with_settings(stop, tt, Play)
    }

    /// Starts from a game's learned tables, so that no move pays for making empty ones that are
    /// thrown away. [`Search::into_learned`] gives them back.
    #[must_use]
    pub fn with_learned(stop: &'a AtomicBool, tt: &'a Table, learned: Learned) -> Search<'a> {
        let mut search = Search::build(stop, tt, learned);
        search.heuristics.kept = true;
        search
    }
}

impl<'a, S: Settings> Search<'a, S> {
    #[must_use]
    pub fn with_settings(stop: &'a AtomicBool, tt: &'a Table, _settings: S) -> Self {
        Search::build(stop, tt, Learned::new())
    }

    fn build(stop: &'a AtomicBool, tt: &'a Table, learned: Learned) -> Self {
        Search {
            limits: Limits::default(),
            stop,
            ponder_hit: None,
            tt,
            tables: None,
            probing: None,
            root_rank: None,
            standing: None,
            chess960: false,
            tunables: Tunables::HCE,
            given: Tunables::DEFAULT,
            iir_plies: depth::IIR_REDUCTION,
            shared_nodes: None,
            worker_index: 0,
            clock: Clock::new(),
            run: Run::new(),
            table: PvTable::new(),
            heuristics: Heuristics::new(learned),
            slots: vec![[Slot::default(); MAX_MOVES]; MAX_PLY].into_boxed_slice(),
            pawns: PawnCache::new(),
            root_depth: 0,
            settings: PhantomData,
            extensions: [0; MAX_PLY + 1],
            reach: [u32::MAX; MAX_PLY],
            excluded: [Move::NULL; MAX_PLY],
            verifying: 0,
            kept: S::Kept::default(),
            #[cfg(debug_assertions)]
            moved: [Move::NULL; MAX_PLY],
            #[cfg(debug_assertions)]
            calls: None,
            #[cfg(debug_assertions)]
            asked: None,
            stats: Stats::default(),
            multipv: 1,
            shown: 1,
            root_filter: Vec::new(),
        }
    }

    pub fn set_limits(&mut self, limits: Limits) {
        self.limits = limits;
    }

    /// For a search whose clock was already running before it started.
    pub fn set_clock_origin(&mut self, origin: Instant) {
        self.clock.origin = Some(origin);
    }

    /// Without this, only `stop` can end a `go ponder`.
    pub fn set_ponder_hit(&mut self, hit: &'a PonderHit) {
        self.ponder_hit = Some(hit);
    }

    pub fn set_chess960(&mut self, on: bool) {
        self.chess960 = on;
    }

    /// Takes effect from the next search, and only when a net evaluates: the handcrafted evaluation
    /// always uses [`Tunables::HCE`].
    pub fn set_tunables(&mut self, tunables: Tunables) {
        self.given = tunables;
    }

    fn choose_tunables(&mut self, board: &Position) {
        self.tunables = if board.scored_by_net() {
            self.given
        } else {
            Tunables::HCE
        };
    }

    pub fn set_multipv(&mut self, n: usize) {
        self.multipv = n.max(1);
        self.shown = self.multipv;
    }

    /// A strength level needs its candidate moves searched even when the GUI asked to see fewer, so
    /// the two counts are kept apart.
    pub fn set_lines(&mut self, shown: usize, level: Option<level::Policy>) {
        self.multipv = level.map_or(shown, |policy| policy.candidates).max(1);
        self.shown = shown.clamp(1, self.multipv);
    }

    /// For tests only. Capped so that a shortened node always has at least one ply left.
    pub fn set_iir_reduction(&mut self, plies: u32) {
        self.iir_plies = plies.min(Tunables::DEFAULT.unsigned(Tunable::IirDepth) - 1);
    }

    /// For tests only.
    #[cfg(debug_assertions)]
    pub fn trace_calls(&mut self) {
        self.calls = Some(Vec::new());
    }

    #[cfg(debug_assertions)]
    #[must_use]
    pub fn calls(&self) -> &[Call] {
        self.calls.as_deref().unwrap_or_default()
    }

    /// `decided` means the tablebases already settled the result at the root, so nothing below it
    /// asks them.
    pub fn set_tables(&mut self, tables: &'a Tables, decided: bool) {
        self.tables = Some(tables);
        self.probing = (!decided).then_some(tables);
    }

    /// Only changes what is printed, never what is played.
    pub fn set_root_rank(&mut self, rank: Option<Rank>) {
        self.root_rank = rank;
    }

    /// Written once for each iteration and never read here, so it cannot change the search.
    pub fn set_standing(&mut self, standing: &'a Mutex<Move>) {
        self.standing = Some(standing);
    }

    fn publish_standing(&self, best: Move) {
        if let Some(standing) = self.standing {
            *lock(standing) = best;
        }
    }

    /// Takes effect from the next search. A move that is not legal at the root is ignored.
    pub fn set_root_filter(&mut self, moves: &[Move]) {
        self.root_filter = moves.to_vec();
    }

    /// Lends `learned` to the search; called again with the same set, it takes it back. Calls must
    /// come in pairs, because each one only swaps the two.
    pub fn swap_learned(&mut self, learned: &mut Learned) {
        std::mem::swap(&mut self.heuristics.history, &mut learned.history);
        std::mem::swap(&mut self.heuristics.conthist, &mut learned.conthist);
        std::mem::swap(&mut self.heuristics.corrhist, &mut learned.corrhist);
        self.heuristics.kept = !self.heuristics.kept;
    }

    /// Gives the learned tables back to the game, so that its next move starts from what this
    /// search has learned.
    #[must_use]
    pub fn into_learned(self) -> Learned {
        Learned {
            history: self.heuristics.history,
            conthist: self.heuristics.conthist,
            corrhist: self.heuristics.corrhist,
        }
    }

    /// Anything added to `Search` must be reset here or written before it is read, or one search
    /// would affect the next. The exceptions are the settings, the pawn cache, the picker's space,
    /// learned tables on loan and the root's count in `extensions`, which is always 0.
    fn begin(&mut self, board: &Position) {
        self.choose_tunables(board);
        self.clock.begin(&self.limits, board.side_to_move());
        self.run.clear();
        self.heuristics.clear();
        self.stats = Stats::default();
        self.excluded = [Move::NULL; MAX_PLY];
        self.reach = [u32::MAX; MAX_PLY];
        self.verifying = 0;
    }

    /// Call this on each thread of one search. `nodes` has one count for each thread, and a thread
    /// writes only its own.
    pub(crate) fn set_parallel(&mut self, worker_index: usize, nodes: &'a [AtomicU64]) {
        self.worker_index = worker_index;
        self.shared_nodes = Some((nodes, worker_index));
    }
}
