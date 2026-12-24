// SPDX-License-Identifier: GPL-3.0-or-later

//! No adjudication and no ply cap: the fifty-move rule bounds a game, and a game with no result is
//! worse than a long one.

use std::io;
use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_core::{Colour, Move, generate_legal};

use crate::position::Position;
use crate::score::Score;
use crate::search::{Learned, Limits, Search, Settings, Verdict, sealed};
use crate::syzygy::Tables;
use crate::transposition_table::Table;

/// Every variant is a rule of chess.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Mate,
    Stalemate,
    Repetition,
    FiftyMoves,
    InsufficientMaterial,
}

impl Ending {
    /// Every ending, each at the index its code names.
    pub const ALL: [Ending; 5] = [
        Ending::Mate,
        Ending::Stalemate,
        Ending::Repetition,
        Ending::FiftyMoves,
        Ending::InsufficientMaterial,
    ];

    /// What a packed record stores, the ending's index in `ALL`.
    #[must_use]
    pub fn code(self) -> u8 {
        match self {
            Ending::Mate => 0,
            Ending::Stalemate => 1,
            Ending::Repetition => 2,
            Ending::FiftyMoves => 3,
            Ending::InsufficientMaterial => 4,
        }
    }

    /// The ending a stored code names, `None` for a code no ending has.
    #[must_use]
    pub fn from_code(code: u8) -> Option<Ending> {
        Ending::ALL.get(usize::from(code)).copied()
    }

    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Ending::Mate => "mate",
            Ending::Stalemate => "stalemate",
            Ending::Repetition => "repetition",
            Ending::FiftyMoves => "fifty",
            Ending::InsufficientMaterial => "material",
        }
    }
}

/// From White's point of view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    White,
    Black,
    Draw,
}

impl Outcome {
    /// Every outcome, each at the index its code names.
    pub const ALL: [Outcome; 3] = [Outcome::White, Outcome::Black, Outcome::Draw];

    /// What a packed record stores, the outcome's index in `ALL`.
    #[must_use]
    pub fn code(self) -> u8 {
        match self {
            Outcome::White => 0,
            Outcome::Black => 1,
            Outcome::Draw => 2,
        }
    }

    /// The outcome a stored code names, `None` for a code no outcome has.
    #[must_use]
    pub fn from_code(code: u8) -> Option<Outcome> {
        Outcome::ALL.get(usize::from(code)).copied()
    }

    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Outcome::White => "1-0",
            Outcome::Black => "0-1",
            Outcome::Draw => "1/2-1/2",
        }
    }
}

/// Mate is read first: a mate on the hundredth quiet ply is still a mate.
#[must_use]
pub fn ending(board: &Board) -> Option<(Ending, Outcome)> {
    if generate_legal(board).is_empty() {
        if !board.in_check() {
            return Some((Ending::Stalemate, Outcome::Draw));
        }
        let winner = match board.side_to_move() {
            Colour::White => Outcome::Black,
            Colour::Black => Outcome::White,
        };
        return Some((Ending::Mate, winner));
    }
    if board.is_repetition() {
        return Some((Ending::Repetition, Outcome::Draw));
    }
    if board.halfmove_clock() >= 100 {
        return Some((Ending::FiftyMoves, Outcome::Draw));
    }
    if board.is_insufficient_material() {
        return Some((Ending::InsufficientMaterial, Outcome::Draw));
    }
    None
}

/// Each move played with its label, `None` where the search did not finish depth 1. Such a search's
/// score is a fallback of 0 or a partial bound, so it labels nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Played {
    pub moves: Vec<(Move, Option<Label>)>,
    pub ending: Ending,
    pub outcome: Outcome,
}

/// A completed iteration's score from the side to move's point of view, with the move it scored and
/// its depth. After a stop the move played can be a later root move, which this still does not name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Label {
    score: Score,
    mv: Move,
    depth: u32,
}

impl Label {
    #[must_use]
    pub const fn score(self) -> Score {
        self.score
    }

    #[must_use]
    pub const fn mv(self) -> Move {
        self.mv
    }

    #[must_use]
    pub const fn depth(self) -> u32 {
        self.depth
    }
}

impl From<Verdict> for Label {
    fn from(verdict: Verdict) -> Label {
        Label {
            score: verdict.score,
            mv: verdict.mv,
            depth: verdict.depth,
        }
    }
}

/// From an empty table; what screens a start, `None` if the search did not finish depth 1.
pub fn probe(board: &mut Position, nodes: u64, tt: &Table) -> Option<Score> {
    tt.clear();
    let stop = AtomicBool::new(false);
    let mut search = Search::new(&stop, tt);
    search.set_limits(node_limit(nodes));
    search.run(board, &mut io::sink());
    label(&search).map(Label::score)
}

/// The same board and node count give the same game, whatever `tt` or an earlier game left behind.
/// One set of histories is lent to every search of the game, so each move starts from what the
/// moves before it learned, and the first from empty tables.
///
/// # Panics
///
/// If the search returns an illegal move.
pub fn play(board: &mut Position, nodes: u64, tt: &Table) -> Played {
    play_as(board, nodes, tt, Switches::default())
}

/// The settings only datagen's searches may take, each off as play has it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Switches {
    /// A quiescence stand-pat cut answers with the stand pat rather than beta.
    pub stand_pat_fail_soft: bool,
    /// The margins read the table's score where its bound beats the static evaluation.
    pub table_margins: bool,
}

impl Switches {
    /// Sets the switch `flag` names from the value it was given, for `run` and `walk` alike.
    ///
    /// # Errors
    ///
    /// A value the flag does not take, or a flag that names no switch.
    pub(super) fn set(&mut self, flag: &str, value: Option<&str>) -> Result<(), String> {
        let (switch, off, on) = match flag {
            "--stand-pat" => (&mut self.stand_pat_fail_soft, "fail-hard", "fail-soft"),
            "--margins" => (&mut self.table_margins, "static", "table"),
            _ => return Err(format!("{flag} names no switch")),
        };
        *switch = match value {
            Some(v) if v == off => false,
            Some(v) if v == on => true,
            _ => {
                let given = value.unwrap_or_default();
                return Err(format!("bad {flag} `{given}`: {off} or {on}"));
            }
        };
        Ok(())
    }
}

/// The one place a setting of the switches becomes a copy of the search: `$run` is evaluated with
/// `$settings` naming that copy, so a game and a walk cannot choose differently.
macro_rules! with_copy {
    ($switches:expr, |$settings:ident| $run:expr) => {
        match ($switches.stand_pat_fail_soft, $switches.table_margins) {
            (false, false) => {
                let $settings = Datagen::<false, false>(());
                $run
            }
            (true, false) => {
                let $settings = Datagen::<true, false>(());
                $run
            }
            (false, true) => {
                let $settings = Datagen::<false, true>(());
                $run
            }
            (true, true) => {
                let $settings = Datagen::<true, true>(());
                $run
            }
        }
    };
}

/// As [`play`], with every search's copy compiled for `switches`.
///
/// # Panics
///
/// If the search returns an illegal move.
pub fn play_as(board: &mut Position, nodes: u64, tt: &Table, switches: Switches) -> Played {
    with_copy!(switches, |settings| play_with(board, nodes, tt, settings))
}

/// Datagen's copies of the search, one for each setting of [`Switches`], each keeping a later root
/// move. Private to this module and made from a private field, so play cannot name or make one.
#[derive(Clone, Copy, Debug)]
struct Datagen<const SOFT_STAND_PAT: bool, const TABLE_MARGINS: bool>(());

impl<const SOFT: bool, const TABLE: bool> sealed::Sealed for Datagen<SOFT, TABLE> {}

impl<const SOFT: bool, const TABLE: bool> Settings for Datagen<SOFT, TABLE> {
    const SOFT_STAND_PAT: bool = SOFT;
    const TABLE_MARGINS: bool = TABLE;
    const KEEPS_LATER: bool = true;
    type Kept = sealed::Evidence;
}

/// The move and score datagen's own copy of the search finds at each position of a line, at `nodes`
/// a search: before each move of `moves` and after the last unless the game has ended there. As a
/// game does, it clears `tt` at the start and carries the histories, and it plays the given moves.
pub fn walk(
    board: &mut Position,
    moves: &[Move],
    nodes: u64,
    tt: &Table,
    switches: Switches,
) -> Vec<(Move, Option<Label>)> {
    with_copy!(switches, |settings| walk_with(
        board, moves, nodes, tt, settings
    ))
}

/// Datagen's search, `tables` probed in it, at each position of a line's moves that its marks
/// name and `None` at the rest. As a game does, it clears `tt` first and carries the histories
/// through every search it makes.
pub fn research(
    board: &mut Position,
    line: (&[Move], &[bool]),
    (nodes, switches): (u64, Switches),
    tt: &Table,
    tables: &Tables,
) -> Vec<Option<Score>> {
    with_copy!(switches, |settings| research_with(
        board, line, nodes, tt, settings, tables
    ))
}

/// As `with_search` sets a game's searches up, with the tables set before the first.
fn research_with<S: Settings>(
    board: &mut Position,
    (moves, wanted): (&[Move], &[bool]),
    nodes: u64,
    tt: &Table,
    settings: S,
    tables: &Tables,
) -> Vec<Option<Score>> {
    tt.clear();
    let stop = AtomicBool::new(false);
    let mut search = Search::with_settings(&stop, tt, settings);
    search.set_limits(node_limit(nodes));
    search.set_tables(tables, false);
    let mut learned = Learned::new();
    search.swap_learned(&mut learned);
    let mut found = Vec::with_capacity(moves.len());
    for (ply, &m) in moves.iter().enumerate() {
        let score = if wanted.get(ply).copied().unwrap_or(false) {
            search.run(board, &mut io::sink());
            label(&search).map(Label::score)
        } else {
            None
        };
        found.push(score);
        board.play(m);
    }
    search.swap_learned(&mut learned);
    found
}

/// A game's searches, made for `body`: the table cleared, `nodes` a search, and one set of
/// histories lent to them all and taken back when `body` returns.
fn with_search<S: Settings, T>(
    tt: &Table,
    nodes: u64,
    settings: S,
    body: impl FnOnce(&mut Search<'_, S>) -> T,
) -> T {
    tt.clear();
    let stop = AtomicBool::new(false);
    let mut search = Search::with_settings(&stop, tt, settings);
    search.set_limits(node_limit(nodes));
    let mut learned = Learned::new();
    search.swap_learned(&mut learned);
    let out = body(&mut search);
    search.swap_learned(&mut learned);
    out
}

fn walk_with<S: Settings>(
    board: &mut Position,
    moves: &[Move],
    nodes: u64,
    tt: &Table,
    settings: S,
) -> Vec<(Move, Option<Label>)> {
    with_search(tt, nodes, settings, |search| {
        let mut found = Vec::new();
        for ply in 0..=moves.len() {
            if ply == moves.len() && ending(board).is_some() {
                break;
            }
            let best = search.run(board, &mut io::sink());
            found.push((best, label(search)));
            if let Some(&m) = moves.get(ply) {
                board.play(m);
            }
        }
        found
    })
}

/// The setting is chosen once per game, so neither copy of the search checks it.
fn play_with<S: Settings>(board: &mut Position, nodes: u64, tt: &Table, settings: S) -> Played {
    with_search(tt, nodes, settings, |search| {
        let mut moves = Vec::new();
        let (ending, outcome) = loop {
            if let Some(end) = ending(board) {
                break end;
            }
            let best = search.run(board, &mut io::sink());
            assert!(
                generate_legal(board).contains(best),
                "the search returned {best:?}, which is not legal"
            );
            moves.push((best, label(search)));
            board.play(best);
        };
        Played {
            moves,
            ending,
            outcome,
        }
    })
}

fn label<S: Settings>(search: &Search<'_, S>) -> Option<Label> {
    search.verdict().map(Label::from)
}

fn node_limit(nodes: u64) -> Limits {
    Limits {
        nodes: Some(nodes),
        ..Limits::default()
    }
}

#[cfg(test)]
mod tests {
    use crate::score;
    use cadence_core::generate_noisy;

    use super::*;
    use crate::eval;
    use crate::search::Play;

    /// Only the side to move's king can move and nothing can be taken, so a horizon node is its
    /// stand pat alone.
    const STAND_PAT: &str = "7k/5q2/8/8/1p6/pP6/P7/7K w - - 0 1";

    /// How far each bench position's line runs.
    const KEPT_PLIES: usize = 40;

    /// Walked along the line play's search plays, datagen's searches give the same label at every
    /// ply and, at some, play a later root move like the completed iteration's in noisiness.
    #[test]
    fn datagen_s_searches_keep_a_later_root_move_and_every_label() {
        let tt = Table::new(crate::transposition_table::DEFAULT_HASH_MB).expect("a table");
        let mut kept = 0;
        for fen in crate::bench::positions().into_iter().take(12) {
            tt.clear();
            let stop = AtomicBool::new(false);
            let mut search = Search::new(&stop, &tt);
            search.set_limits(node_limit(crate::datagen::NODES));
            let mut learned = Learned::new();
            search.swap_learned(&mut learned);
            let mut board = Position::new(Board::from_fen(fen).expect("a bench position"));
            let mut plain = Vec::new();
            for _ in 0..KEPT_PLIES {
                if ending(&board).is_some() {
                    break;
                }
                let best = search.run(&mut board, &mut io::sink());
                plain.push((best, label(&search)));
                board.play(best);
            }
            search.swap_learned(&mut learned);
            let line: Vec<Move> = plain.iter().map(|&(m, _)| m).collect();
            let mut board = Position::new(Board::from_fen(fen).expect("a bench position"));
            let walked = walk(
                &mut board,
                &line,
                crate::datagen::NODES,
                &tt,
                Switches::default(),
            );
            for (ply, (&(m, got), &(p, want))) in walked.iter().zip(&plain).enumerate() {
                assert_eq!(got, want, "{fen}, ply {ply}");
                if let Some(named) = got.map(Label::mv).filter(|&named| named != m) {
                    assert_eq!(
                        named.is_noisy(),
                        m.is_noisy(),
                        "{fen}, ply {ply}, its label"
                    );
                }
                if m != p {
                    kept += 1;
                    assert_eq!(m.is_noisy(), p.is_noisy(), "{fen}, ply {ply}");
                }
            }
        }
        assert!(kept > 0, "no datagen search played a later root move");
    }

    fn cut<S: Settings>(settings: S, beta: Score) -> Score {
        let stop = AtomicBool::new(false);
        let tt = Table::new(crate::transposition_table::DEFAULT_HASH_MB).expect("a table");
        let mut board = Position::new(Board::from_fen(STAND_PAT).expect("a fen"));
        let mut search = Search::with_settings(&stop, &tt, settings);
        search.node_window(&mut board, 0, 1, score::below(beta), beta)
    }

    /// Asked with a window far below its stand pat, play's copy answers with beta and datagen's
    /// with the stand pat.
    #[test]
    fn a_stand_pat_cut_answers_beta_in_play_s_copy_and_the_stand_pat_in_datagen_s() {
        let board = Board::from_fen(STAND_PAT).expect("a fen");
        assert!(
            generate_noisy(&board).is_empty(),
            "the side to move can take"
        );
        let stand_pat = eval::evaluate(&board);
        let beta = score::lowered_by(stand_pat, 100);
        assert_eq!(cut(Play, beta), beta, "play's copy");
        assert_eq!(
            cut(Datagen::<true, false>(()), beta),
            stand_pat,
            "datagen's copy"
        );
        assert_eq!(
            cut(Datagen::<true, true>(()), beta),
            stand_pat,
            "with the table's margins"
        );
        assert_eq!(
            cut(Datagen::<false, true>(()), beta),
            beta,
            "the table's margins alone"
        );
    }

    /// Kiwipete, a middlegame with captures on both sides.
    const MARGINS: &str = "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1";

    /// The same search in play's copy and in each of datagen's.
    fn nodes_at<S: Settings>(settings: S, depth: u32) -> u64 {
        let stop = AtomicBool::new(false);
        let tt = Table::new(crate::transposition_table::DEFAULT_HASH_MB).expect("a table");
        let mut board = Position::new(Board::from_fen(MARGINS).expect("a fen"));
        let mut search = Search::with_settings(&stop, &tt, settings);
        search.set_limits(Limits {
            depth: Some(depth),
            ..Limits::default()
        });
        search.run(&mut board, &mut io::sink());
        search.nodes()
    }

    /// The table's margins reach the tree in datagen's copy, and its other copies search play's.
    #[test]
    fn the_tables_margins_reach_datagen_s_copy_and_not_play_s() {
        let play = nodes_at(Play, 6);
        assert_ne!(
            nodes_at(Datagen::<false, true>(()), 6),
            play,
            "the table's margins"
        );
        assert_eq!(nodes_at(Datagen::<false, false>(()), 6), play, "both off");
    }

    /// Each flag sets its own switch from either of its two values, and anything else is refused by
    /// name.
    #[test]
    fn a_flag_sets_its_switch_and_refuses_another_value() {
        let mut switches = Switches::default();
        assert_eq!(switches.set("--stand-pat", Some("fail-soft")), Ok(()));
        assert_eq!(switches.set("--margins", Some("table")), Ok(()));
        assert!(switches.stand_pat_fail_soft && switches.table_margins);
        assert_eq!(switches.set("--stand-pat", Some("fail-hard")), Ok(()));
        assert_eq!(switches.set("--margins", Some("static")), Ok(()));
        assert_eq!(switches, Switches::default());
        let soft = switches.set("--stand-pat", Some("table"));
        assert_eq!(
            soft,
            Err("bad --stand-pat `table`: fail-hard or fail-soft".to_string())
        );
        let margins = switches.set("--margins", None);
        assert_eq!(
            margins,
            Err("bad --margins ``: static or table".to_string())
        );
        assert!(switches.set("--nodes", Some("1")).is_err());
        assert_eq!(switches, Switches::default());
    }

    /// Enough for the four copies to play four games, and few enough to play each to its end twice.
    const WALKED_NODES: u64 = 2_000;

    /// Under each setting of the switches a walk along a game finds every move and label the game
    /// recorded, so the walk's copy of the search is the game's. No two settings play one game, or
    /// a walk sent to another setting's copy would pass.
    #[test]
    fn a_walk_along_a_game_finds_its_moves_and_labels_under_every_setting() {
        let tt = Table::new(crate::transposition_table::DEFAULT_HASH_MB).expect("a table");
        let mut games: Vec<(Switches, Played)> = Vec::new();
        for stand_pat_fail_soft in [false, true] {
            for table_margins in [false, true] {
                let switches = Switches {
                    stand_pat_fail_soft,
                    table_margins,
                };
                let mut board = Position::new(Board::from_fen(MARGINS).expect("a fen"));
                let game = play_as(&mut board, WALKED_NODES, &tt, switches);
                let line: Vec<Move> = game.moves.iter().map(|&(m, _)| m).collect();
                let mut board = Position::new(Board::from_fen(MARGINS).expect("a fen"));
                let walked = walk(&mut board, &line, WALKED_NODES, &tt, switches);
                assert_eq!(walked, game.moves, "{switches:?}");
                for (other, earlier) in &games {
                    assert_ne!(earlier, &game, "{other:?} and {switches:?}");
                }
                games.push((switches, game));
            }
        }
    }
}
