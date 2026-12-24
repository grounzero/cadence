// SPDX-License-Identifier: GPL-3.0-or-later

//! Every rule that answers a node before its moves are searched, or gives a move up unsearched,
//! asked in every state the rules of the game decide. A count the search keeps is classed here as
//! one of those rules or as none, so a new one fails until it is classed.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::{MAX_PLY, generate_legal, parse_uci};
use cadence_engine::eval;
use cadence_engine::score::{self, DRAW, INFINITE, Score, mated_in};
use cadence_engine::search::{Limits, futility_margin, reverse_futility_margin, singular_beta};
use cadence_engine::transposition_table::{Bound, Table};
use cadence_engine::tune::{Tunable, Tunables};
use support::{position, table};

/// The handcrafted set, which every search here reads but multicut's.
const HCE: &Tunables = &Tunables::HCE;

/// A net's set, which multicut's searches read: only a net's search asks the singular question.
const DEFAULT: &Tunables = &Tunables::DEFAULT;

/// The score multicut's planted entry stores, so far below every line asked here that each move the
/// verification leaves reaches its singular beta.
const PLANTED: i16 = -1_000;

/// A rule that returns a node's value without searching its moves, or leaves a move unsearched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Exit {
    ReverseFutility,
    NullMove,
    CaptureProbe,
    Multicut,
    Futility,
    LateMove,
    Stored,
    QuiescenceStored,
    StandPat,
    LastPly,
}

const EXITS: [Exit; 10] = [
    Exit::ReverseFutility,
    Exit::NullMove,
    Exit::CaptureProbe,
    Exit::Multicut,
    Exit::Futility,
    Exit::LateMove,
    Exit::Stored,
    Exit::QuiescenceStored,
    Exit::StandPat,
    Exit::LastPly,
];

/// A state in which the rules of the game give the node's value.
#[derive(Clone, Copy, Debug)]
enum State {
    Mated,
    Stalemated,
    Hundredth,
    NinetyNinth,
    Repeated,
    Insufficient,
}

const STATES: [State; 6] = [
    State::Mated,
    State::Stalemated,
    State::Hundredth,
    State::NinetyNinth,
    State::Repeated,
    State::Insufficient,
];

/// The game's value at a node the rules decide, or its floor where one move escapes the rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
    Mated,
    Drawn,
    AboveDraw,
}

/// The counts that count a rule's answer or the moves it gave up, each with its rule, in the order
/// of [`Asked::counts`].
const ANSWERS: [(&str, Exit); 7] = [
    ("reverse_futility_cutoffs", Exit::ReverseFutility),
    ("null_cutoffs", Exit::NullMove),
    ("probcut_cutoffs", Exit::CaptureProbe),
    ("multicut_cutoffs", Exit::Multicut),
    ("futility_skipped", Exit::Futility),
    ("lmp_skipped", Exit::LateMove),
    ("quiescence_table_cutoffs", Exit::QuiescenceStored),
];

/// Every other count the search keeps: tries, refusals, reductions, ordering and evaluation. A
/// cutoff on the stored move searched first is a searched move's, so it is here too.
const OTHERS: &[&str] = &[
    "corrhist_updates",
    "corrhist_applied",
    "null_attempts",
    "null_refused_material",
    "null_refused_table",
    "lmr_reductions",
    "lmr_researches",
    "lmr_pv_lessened",
    "lmr_cut_reduced_more",
    "lmr_losing_captures",
    "history_reduced_less",
    "history_reduced_more",
    "history_debits",
    "continuation_credits",
    "continuation_debits",
    "continuation_absent",
    "futility_nodes",
    "futility_kept_check",
    "lmp_nodes",
    "lmp_kept_check",
    "reverse_futility_refused_window",
    "probcut_attempts",
    "probcut_searches",
    "probcut_refused_window",
    "iir_nodes",
    "stored_first",
    "stored_first_cutoffs",
    "singular_tests",
    "singular_nested",
    "singular_extensions",
    "singular_nodes",
    "evasion_lists",
    "evasion_lists_reordered",
    "probcut_exchanges",
    "quiescence_exchanges",
    "evasion_exchanges",
    "static_evals",
    "table_evals",
];

/// A FEN and the moves made from it, as a search makes them, to reach the node asked.
type Line = (&'static str, &'static [&'static str]);

/// A queen against a bare king, the queen's side to move: at a low clock, at the ninety-ninth
/// half-move and at the hundredth.
const QUEEN: Line = ("6k1/8/8/8/8/3Q4/8/K7 b - - 0 60", &["g8h8"]);
const QUEEN_99: Line = ("6k1/8/8/8/8/3Q4/8/K7 b - - 98 60", &["g8h8"]);
const QUEEN_100: Line = ("6k1/8/8/8/8/3Q4/8/K7 b - - 99 60", &["g8h8"]);

/// A queen each with Black's undefended and White to move.
const TAKE: Line = ("3q3k/5pp1/7p/8/8/8/5PPP/3Q2K1 b - - 0 60", &["h8g8"]);
const TAKE_100: Line = ("3q3k/5pp1/7p/8/8/8/5PPP/3Q2K1 b - - 99 60", &["h8g8"]);

/// A king and three pawns to move against a queen.
const PAWNS: Line = ("7k/ppp5/8/8/8/3Q4/8/1K6 w - - 0 60", &["b1a1"]);
const PAWNS_100: Line = ("7k/ppp5/8/8/8/3Q4/8/1K6 w - - 99 60", &["b1a1"]);

/// A rook to move against a queen and a pawn it can take. The capture is searched first and
/// loses, and at the ninety-ninth half-move every quiet move after it draws.
const CAPTURE: Line = ("4r2k/Q7/8/4P3/8/8/8/1K6 w - - 0 60", &["b1a1"]);
const CAPTURE_99: Line = ("4r2k/Q7/8/4P3/8/8/8/1K6 w - - 98 60", &["b1a1"]);

/// A queen and a pawn against a bare king. At the ninety-ninth half-move only the pawn's moves,
/// generated last, keep more than the draw.
const QUEEN_PAWN: Line = ("6k1/8/8/8/8/3Q4/P7/K7 b - - 0 60", &["g8h8"]);
const QUEEN_PAWN_99: Line = ("6k1/8/8/8/8/3Q4/P7/K7 b - - 98 60", &["g8h8"]);

/// White, a queen for a rook ahead, mated on the back rank. Its likes are the rook moved quietly
/// and the rook left where the queen takes it.
const MATE: &str = "4r2k/8/8/8/8/8/Q4PPP/6K1 b - - 0 60";
const MATED: Line = (MATE, &["e8e1"]);
const MATED_QUIET: Line = (MATE, &["e8e7"]);
const MATED_HANGS: Line = (MATE, &["e8a8"]);

/// White, two bishops ahead, left without a move by the pawn's advance. Its like has one move.
const STALEMATE: &str = "k7/8/8/8/7p/1p3p2/1P3P1P/B5BK b - - 0 60";
const STALEMATED: Line = (STALEMATE, &["h4h3"]);
const STALEMATE_FREE: Line = (STALEMATE, &["a8b8"]);

/// The first three positions with the kings gone out and back, so each repeats its first, and
/// each one's like half way.
const QUEEN_FEN: &str = "7k/8/8/8/8/3Q4/8/K7 w - - 0 60";
const QUEEN_REPEATED: Line = (QUEEN_FEN, &["a1a2", "h8g8", "a2a1", "g8h8"]);
const QUEEN_HALF: Line = (QUEEN_FEN, &["a1a2", "h8g8"]);
const TAKE_FEN: &str = "3q2k1/5pp1/7p/8/8/8/5PPP/3Q2K1 w - - 0 60";
const TAKE_REPEATED: Line = (TAKE_FEN, &["g1h1", "g8h8", "h1g1", "h8g8"]);
const TAKE_HALF: Line = (TAKE_FEN, &["g1h1", "g8h8"]);
const PAWNS_FEN: &str = "7k/ppp5/8/8/8/3Q4/8/K7 b - - 0 60";
const PAWNS_REPEATED: Line = (PAWNS_FEN, &["h8g8", "a1a2", "g8h8", "a2a1"]);
const PAWNS_HALF: Line = (PAWNS_FEN, &["h8g8", "a1a2"]);

/// Material that cannot mate: a bishop ahead to move, a bishop each on one colour with one to
/// take, and a bare king to move. Each one's like has a pawn besides.
const BISHOP: Line = ("6k1/8/8/8/8/3B4/8/K7 b - - 0 60", &["g8h8"]);
const BISHOP_PAWN: Line = ("6k1/8/8/8/8/3B4/1P6/K7 b - - 0 60", &["g8h8"]);
const BISHOPS: Line = ("6k1/8/8/8/3b4/8/8/1K4B1 b - - 0 60", &["g8h8"]);
const BISHOPS_PAWN: Line = ("6k1/8/8/8/3b4/8/2P5/1K4B1 b - - 0 60", &["g8h8"]);
const BARE: Line = ("8/8/4k3/8/8/3B4/8/1K6 w - - 0 60", &["b1a1"]);
const BARE_PAWN: Line = ("8/8/4k3/8/8/3B4/1P6/1K6 w - - 0 60", &["b1a1"]);

/// What one rule owes one state.
enum Cell {
    /// The node, a like node the state does not hold, and the game's value at the node.
    Row(Line, Line, Value),
    /// The state leaves the rule nothing to answer.
    Never,
    /// The node's answer is not yet the game's, with what it stands on instead.
    Open(Line, Value, &'static str),
}

/// Every rule against every state, with no arm left to a wildcard. A rule or a state added
/// fails to compile here until it has its cells.
fn cell(state: State, exit: Exit) -> Cell {
    use Exit::{
        CaptureProbe, Futility, LastPly, LateMove, Multicut, NullMove, QuiescenceStored,
        ReverseFutility, StandPat, Stored,
    };
    match state {
        State::Mated => match exit {
            // The question needs a legal table move, and a mated side has none.
            Multicut => Cell::Never,
            CaptureProbe => Cell::Row(MATED, MATED_HANGS, Value::Mated),
            ReverseFutility | NullMove | Futility | LateMove | Stored | QuiescenceStored
            | StandPat | LastPly => Cell::Row(MATED, MATED_QUIET, Value::Mated),
        },
        State::Stalemated => match exit {
            // A side without a move has no capture to probe, no move to give up and no table move
            // to ask about.
            CaptureProbe | Multicut | Futility | LateMove => Cell::Never,
            ReverseFutility | NullMove | Stored | QuiescenceStored | StandPat | LastPly => {
                Cell::Row(STALEMATED, STALEMATE_FREE, Value::Drawn)
            }
        },
        State::Hundredth => match exit {
            CaptureProbe => Cell::Row(TAKE_100, TAKE, Value::Drawn),
            Futility | LateMove => Cell::Row(PAWNS_100, PAWNS, Value::Drawn),
            ReverseFutility | NullMove | Multicut | Stored | QuiescenceStored | StandPat
            | LastPly => Cell::Row(QUEEN_100, QUEEN, Value::Drawn),
        },
        State::NinetyNinth => match exit {
            // A capture or a promotion resets the count, so the rule decides no node that has one.
            CaptureProbe => Cell::Never,
            Futility => Cell::Row(CAPTURE_99, CAPTURE, Value::Drawn),
            LateMove => Cell::Row(QUEEN_PAWN_99, QUEEN_PAWN, Value::AboveDraw),
            LastPly => Cell::Open(
                QUEEN_99,
                Value::Drawn,
                "the last ply stands on the evaluation",
            ),
            ReverseFutility | NullMove | Multicut | Stored | QuiescenceStored | StandPat => {
                Cell::Row(QUEEN_99, QUEEN, Value::Drawn)
            }
        },
        State::Repeated => match exit {
            CaptureProbe => Cell::Row(TAKE_REPEATED, TAKE_HALF, Value::Drawn),
            Futility | LateMove => Cell::Row(PAWNS_REPEATED, PAWNS_HALF, Value::Drawn),
            // The like is the same position first reached, so the table holds its answer.
            Stored | QuiescenceStored => Cell::Row(QUEEN_REPEATED, QUEEN, Value::Drawn),
            ReverseFutility | NullMove | Multicut | StandPat | LastPly => {
                Cell::Row(QUEEN_REPEATED, QUEEN_HALF, Value::Drawn)
            }
        },
        State::Insufficient => match exit {
            CaptureProbe => Cell::Row(BISHOPS, BISHOPS_PAWN, Value::Drawn),
            Futility | LateMove => Cell::Row(BARE, BARE_PAWN, Value::Drawn),
            ReverseFutility | NullMove | Multicut | Stored | QuiescenceStored | StandPat
            | LastPly => Cell::Row(BISHOP, BISHOP_PAWN, Value::Drawn),
        },
    }
}

/// One question's answer, beside what set it and what the search counted.
#[derive(Debug)]
struct Asked {
    score: Score,
    eval: Score,
    alpha: Score,
    beta: Score,
    ply: usize,
    nodes: u64,
    /// In the order of [`ANSWERS`].
    counts: [u64; 7],
}

/// The depth, ply and window a rule is asked at, from the node's static evaluation. At a decided
/// node the skip rules' alpha stands a point under the game's value where they still answer
/// there, so a move wrongly given up fails low.
fn question(
    exit: Exit,
    eval: Score,
    plies: usize,
    decided: Option<Value>,
) -> (u32, usize, Score, Score) {
    let returned = score::lowered_by(eval, reverse_futility_margin(HCE, 1));
    let futile = score::raised_by(eval, futility_margin(HCE, 1));
    let (depth, beta) = match exit {
        Exit::ReverseFutility => (1, Some(returned)),
        // A point above where reverse futility returns, so the pass is the first to answer.
        Exit::NullMove => (1, Some(score::above(returned))),
        Exit::CaptureProbe => (
            HCE.unsigned(Tunable::ProbcutDepth),
            Some(score::raised_by(eval, 100)),
        ),
        // Open, so no margin rule and no capture probe answers first, and closed at the planted
        // entry's singular beta.
        Exit::Multicut => {
            let depth = DEFAULT.unsigned(Tunable::SingularDepth);
            let margin = DEFAULT.get(Tunable::SingularMargin);
            let beta = singular_beta(score::from_tt(PLANTED, plies), depth, margin);
            return (depth, plies, -INFINITE, beta);
        }
        Exit::Futility if decided == Some(Value::Drawn) => {
            (1, Some(score::above(futile.max(score::below(DRAW)))))
        }
        Exit::Futility => (1, Some(score::above(futile))),
        Exit::LateMove if decided == Some(Value::AboveDraw) => (1, Some(score::above(DRAW))),
        // A point below the margin's alpha, so only the count gives moves up.
        Exit::LateMove => (1, Some(futile)),
        Exit::QuiescenceStored | Exit::StandPat => (0, Some(eval)),
        Exit::Stored => (2, None),
        Exit::LastPly => (1, None),
    };
    let ply = if exit == Exit::LastPly {
        MAX_PLY
    } else {
        plies
    };
    beta.map_or((depth, ply, -INFINITE, INFINITE), |beta| {
        (depth, ply, score::below(beta), beta)
    })
}

/// A rule's question put to the node at the end of `line`. Its moves are made as a search makes
/// them, so the null move is open to the node and an earlier position of the line can repeat.
fn ask(exit: Exit, (fen, moves): Line, decided: Option<Value>, tt: &Table) -> Asked {
    let mut board = if exit == Exit::Multicut {
        support::netted(fen)
    } else {
        position(fen)
    };
    for uci in moves {
        let m = parse_uci(&generate_legal(&board), uci).expect("a legal move");
        board.make_move(m);
    }
    let eval = eval::evaluate(&board);
    let (depth, ply, alpha, beta) = question(exit, eval, moves.len(), decided);
    // A lower bound one ply shallower than the question, so it is evidence and not a cutoff.
    if exit == Exit::Multicut
        && let Some(&first) = generate_legal(&board).as_slice().first()
    {
        let below = u8::try_from(depth - 1).expect("a small depth");
        tt.store(board.key(), first, PLANTED, below, Bound::Lower);
    }
    let stop = AtomicBool::new(false);
    let mut search = support::search(Limits::depth(depth.max(1)), &stop, tt);
    let score = search.node_window(&mut board, depth, ply, alpha, beta);
    Asked {
        score,
        eval,
        alpha,
        beta,
        ply,
        nodes: search.nodes(),
        counts: [
            search.reverse_futility_cutoffs(),
            search.null_cutoffs(),
            search.probcut_cutoffs(),
            search.multicut_cutoffs(),
            search.futility_skipped(),
            search.lmp_skipped(),
            search.quiescence_table_cutoffs(),
        ],
    }
}

/// Whether the search counted an answer of `rule`, or a move it gave up.
fn counted(rule: Exit, asked: &Asked) -> bool {
    ANSWERS
        .iter()
        .position(|&(_, counts)| counts == rule)
        .is_some_and(|i| asked.counts[i] > 0)
}

/// Whether the rule answered a question asked twice on one table: by its count where it has one,
/// and otherwise by the single node its answer takes.
fn fired(exit: Exit, first: &Asked, second: &Asked) -> bool {
    match exit {
        Exit::ReverseFutility | Exit::NullMove | Exit::CaptureProbe | Exit::Futility => {
            counted(exit, first)
        }
        // The node and its verification are two; a third is a move the verification searched, so
        // the cut stands on a move and not on a margin.
        Exit::Multicut => counted(exit, first) && first.nodes > 2,
        Exit::LateMove => counted(exit, first) && !counted(Exit::Futility, first),
        Exit::Stored => first.nodes > 1 && second.nodes == 1 && second.score == first.score,
        Exit::QuiescenceStored => counted(exit, second),
        Exit::StandPat => first.nodes == 1 && first.score >= first.beta,
        Exit::LastPly => first.nodes == 1 && first.score == first.eval,
    }
}

/// Whether an answer is the game's: on the value's side of alpha, and the value itself where the
/// window is open or the node is mated. A floor is held only from an alpha at or above the draw.
fn agrees(asked: &Asked, value: Value) -> bool {
    let (value, exact) = match value {
        Value::Mated => (mated_in(asked.ply), true),
        Value::Drawn => (DRAW, asked.beta > score::above(asked.alpha)),
        Value::AboveDraw => return asked.alpha < DRAW || asked.score > asked.alpha,
    };
    (value > asked.alpha) == (asked.score > asked.alpha) && (!exact || asked.score == value)
}

/// Each rule answers its question at a node like the state's. At the state's node the answer is the
/// game's and neither skip rule gives a move up, with a stored result asked for on the table its
/// like filled.
#[test]
fn each_rule_answers_as_the_game_does_in_each_decided_state() {
    let mut wrong = Vec::new();
    for state in STATES {
        for exit in EXITS {
            let at = format!("{state:?} with {exit:?}");
            let shared = matches!(exit, Exit::Stored | Exit::QuiescenceStored);
            let skips = matches!(exit, Exit::Futility | Exit::LateMove);
            let twice = |line: Line, decided: Option<Value>, tt: &Table| {
                [ask(exit, line, decided, tt), ask(exit, line, decided, tt)]
            };
            match cell(state, exit) {
                Cell::Never => {}
                Cell::Row(node, like, value) => {
                    let tt = table();
                    let [first, second] = twice(like, None, &tt);
                    if !fired(exit, &first, &second) {
                        wrong.push(format!(
                            "{at}: unanswered at its like: {first:?}, {second:?}"
                        ));
                    }
                    let fresh = table();
                    let answers = twice(node, Some(value), if shared { &tt } else { &fresh });
                    let read = if shared { 2 } else { 1 };
                    for asked in answers.iter().take(read) {
                        if !agrees(asked, value) {
                            wrong.push(format!("{at}: {asked:?}"));
                        }
                        if skips && counted(exit, asked) {
                            wrong.push(format!("{at}: a move given up: {asked:?}"));
                        }
                    }
                }
                Cell::Open(node, value, why) => {
                    let asked = ask(exit, node, Some(value), &table());
                    if agrees(&asked, value) {
                        wrong.push(format!(
                            "{at}: the game's answer now, where {why}: {asked:?}"
                        ));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The names of the counts the search keeps, read from its source.
fn kept_counts() -> Vec<&'static str> {
    let source = include_str!("../src/search/counters.rs");
    let (_, rest) = source
        .split_once("struct Stats {")
        .expect("the struct of counts");
    let (fields, _) = rest.split_once("\n}").expect("the struct's end");
    fields
        .lines()
        .filter_map(|line| line.trim().strip_prefix("pub(super) "))
        .filter_map(|field| field.strip_suffix(": Counter,"))
        .collect()
}

/// A count added to the search is classed as a rule's answer, with that rule's cells, or as none.
#[test]
fn every_count_the_search_keeps_is_classed() {
    let mut kept = kept_counts();
    assert!(kept.len() > ANSWERS.len(), "the counts were not read");
    let mut classed: Vec<&str> = ANSWERS.iter().map(|&(name, _)| name).collect();
    classed.extend(OTHERS);
    kept.sort_unstable();
    classed.sort_unstable();
    assert_eq!(
        kept, classed,
        "a count is unclassed, or a classed one is gone"
    );
}
