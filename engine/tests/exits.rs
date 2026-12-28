// SPDX-License-Identifier: GPL-3.0-or-later

//! Some rules give a node's score without searching its moves, or leave a move unsearched. Each is
//! asked here wherever the rules of chess already settle the score, and a count added to the search
//! fails a test here until it is listed.

mod support;

use std::sync::atomic::AtomicBool;

use cadence_core::{MAX_PLY, generate_legal, parse_uci};
use cadence_engine::eval;
use cadence_engine::score::{self, DRAW, INFINITE, Score, mated_in};
use cadence_engine::search::{Limits, futility_margin, reverse_futility_margin, singular_beta};
use cadence_engine::transposition_table::{Bound, Table};
use cadence_engine::tune::{Tunable, Tunables};
use support::{position, table};

/// The handcrafted evaluation's parameters, which every search here reads except multicut's.
const HCE: &Tunables = &Tunables::HCE;

/// Used for multicut, because the handcrafted evaluation's search never asks the singular question.
const DEFAULT: &Tunables = &Tunables::DEFAULT;

/// The score stored for multicut's table move. It is so low that any other move beats the singular
/// beta worked out from it.
const PLANTED: i16 = -1_000;

/// A rule that gives a node's score without searching its moves, or that leaves a move unsearched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Exit {
    ReverseFutility,
    NullMove,
    CaptureProbe,
    Multicut,
    Futility,
    LateMove,
    LosingQuiet,
    Stored,
    QuiescenceStored,
    StandPat,
    LastPly,
}

const EXITS: [Exit; 11] = [
    Exit::ReverseFutility,
    Exit::NullMove,
    Exit::CaptureProbe,
    Exit::Multicut,
    Exit::Futility,
    Exit::LateMove,
    Exit::LosingQuiet,
    Exit::Stored,
    Exit::QuiescenceStored,
    Exit::StandPat,
    Exit::LastPly,
];

/// A situation in which the rules of chess settle the score, whatever the evaluation says.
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

/// The score the rules of chess give. `AboveDraw` is for a node where one kind of move escapes the
/// draw, so the score is only known to be higher than a draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
    Mated,
    Drawn,
    AboveDraw,
}

/// The counts that show a rule answered a node or gave up a move. Must be in the order of
/// [`Asked::counts`], which is matched to this list by position.
const ANSWERS: [(&str, Exit); 8] = [
    ("reverse_futility_cutoffs", Exit::ReverseFutility),
    ("null_cutoffs", Exit::NullMove),
    ("probcut_cutoffs", Exit::CaptureProbe),
    ("multicut_cutoffs", Exit::Multicut),
    ("futility_skipped", Exit::Futility),
    ("lmp_skipped", Exit::LateMove),
    ("see_quiet_skipped", Exit::LosingQuiet),
    ("quiescence_table_cutoffs", Exit::QuiescenceStored),
];

/// The counts that show neither. `stored_first_cutoffs` is one of them, because the stored move was
/// searched before it cut the node.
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
    "see_quiet_kept_check",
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
    "see_quiet_exchanges",
    "static_evals",
    "table_evals",
];

/// A FEN and the moves that lead from it to the node to ask about.
type Line = (&'static str, &'static [&'static str]);

/// White is a queen up with the move. The number in a name is the half-move count at the node,
/// which is one more than the FEN's because the line's move adds one.
const QUEEN: Line = ("6k1/8/8/8/8/3Q4/8/K7 b - - 0 60", &["g8h8"]);
const QUEEN_99: Line = ("6k1/8/8/8/8/3Q4/8/K7 b - - 98 60", &["g8h8"]);
const QUEEN_100: Line = ("6k1/8/8/8/8/3Q4/8/K7 b - - 99 60", &["g8h8"]);

/// White has the move and can take an undefended queen.
const TAKE: Line = ("3q3k/5pp1/7p/8/8/8/5PPP/3Q2K1 b - - 0 60", &["h8g8"]);
const TAKE_100: Line = ("3q3k/5pp1/7p/8/8/8/5PPP/3Q2K1 b - - 99 60", &["h8g8"]);

/// Black has the move, with a king and three pawns against a queen.
const PAWNS: Line = ("7k/ppp5/8/8/8/3Q4/8/1K6 w - - 0 60", &["b1a1"]);
const PAWNS_100: Line = ("7k/ppp5/8/8/8/3Q4/8/1K6 w - - 99 60", &["b1a1"]);

/// Black can take a pawn with its rook, which is searched first and loses. At the ninety-ninth
/// half-move every quiet move after that draws, so giving those up would miss the draw.
const CAPTURE: Line = ("4r2k/Q7/8/4P3/8/8/8/1K6 w - - 0 60", &["b1a1"]);
const CAPTURE_99: Line = ("4r2k/Q7/8/4P3/8/8/8/1K6 w - - 98 60", &["b1a1"]);

/// At the ninety-ninth half-move only White's pawn moves escape the draw. They are generated last,
/// so a rule that gives up late moves could lose them.
const QUEEN_PAWN: Line = ("6k1/8/8/8/8/3Q4/P7/K7 b - - 0 60", &["g8h8"]);
const QUEEN_PAWN_99: Line = ("6k1/8/8/8/8/3Q4/P7/K7 b - - 98 60", &["g8h8"]);

/// White has a queen for a rook but is mated on the back rank. In the other two lines there is no
/// mate: the rook makes a quiet move, or goes where the queen can take it.
const MATE: &str = "4r2k/8/8/8/8/8/Q4PPP/6K1 b - - 0 60";
const MATED: Line = (MATE, &["e8e1"]);
const MATED_QUIET: Line = (MATE, &["e8e7"]);
const MATED_HANGS: Line = (MATE, &["e8a8"]);

/// White is two bishops up, but the pawn's advance leaves it without a move. In the other line it
/// still has one.
const STALEMATE: &str = "k7/8/8/8/7p/1p3p2/1P3P1P/B5BK b - - 0 60";
const STALEMATED: Line = (STALEMATE, &["h4h3"]);
const STALEMATE_FREE: Line = (STALEMATE, &["a8b8"]);

/// The kings step out and back, so the last position repeats the first. The `_HALF` lines stop half
/// way, before anything has repeated.
const QUEEN_FEN: &str = "7k/8/8/8/8/3Q4/8/K7 w - - 0 60";
const QUEEN_REPEATED: Line = (QUEEN_FEN, &["a1a2", "h8g8", "a2a1", "g8h8"]);
const QUEEN_HALF: Line = (QUEEN_FEN, &["a1a2", "h8g8"]);
const TAKE_FEN: &str = "3q2k1/5pp1/7p/8/8/8/5PPP/3Q2K1 w - - 0 60";
const TAKE_REPEATED: Line = (TAKE_FEN, &["g1h1", "g8h8", "h1g1", "h8g8"]);
const TAKE_HALF: Line = (TAKE_FEN, &["g1h1", "g8h8"]);
const PAWNS_FEN: &str = "7k/ppp5/8/8/8/3Q4/8/K7 b - - 0 60";
const PAWNS_REPEATED: Line = (PAWNS_FEN, &["h8g8", "a1a2", "g8h8", "a2a1"]);
const PAWNS_HALF: Line = (PAWNS_FEN, &["h8g8", "a1a2"]);

/// Neither side has enough material to mate, so these are draws whatever the evaluation says. The
/// `_PAWN` lines add a pawn, so they are not.
const BISHOP: Line = ("6k1/8/8/8/8/3B4/8/K7 b - - 0 60", &["g8h8"]);
const BISHOP_PAWN: Line = ("6k1/8/8/8/8/3B4/1P6/K7 b - - 0 60", &["g8h8"]);
const BISHOPS: Line = ("6k1/8/8/8/3b4/8/8/1K4B1 b - - 0 60", &["g8h8"]);
const BISHOPS_PAWN: Line = ("6k1/8/8/8/3b4/8/2P5/1K4B1 b - - 0 60", &["g8h8"]);
const BARE: Line = ("8/8/4k3/8/8/3B4/8/1K6 w - - 0 60", &["b1a1"]);
const BARE_PAWN: Line = ("8/8/4k3/8/8/3B4/1P6/1K6 w - - 0 60", &["b1a1"]);

/// White has few quiet moves, so that late move pruning does not give the knight's moves up first.
const KNIGHT: Line = ("6k1/8/8/8/1p6/4p3/8/KN6 b - - 0 60", &["g8h8"]);
const KNIGHT_99: Line = ("6k1/8/8/8/1p6/4p3/8/KN6 b - - 98 60", &["g8h8"]);
const KNIGHT_100: Line = ("6k1/8/8/8/1p6/4p3/8/KN6 b - - 99 60", &["g8h8"]);
const KNIGHT_FEN: &str = "7k/8/8/8/1pp5/4p3/8/KN6 w - - 0 60";
const KNIGHT_REPEATED: Line = (KNIGHT_FEN, &["a1a2", "h8g8", "a2a1", "g8h8"]);
const KNIGHT_HALF: Line = (KNIGHT_FEN, &["a1a2", "h8g8"]);
const KNIGHT_MATE: &str = "4r2k/8/8/8/p7/3p2p1/6P1/N6K b - - 0 60";
const KNIGHT_MATED: Line = (KNIGHT_MATE, &["e8e1"]);
const KNIGHT_MATED_QUIET: Line = (KNIGHT_MATE, &["e8e7"]);
/// The king has one move, so the knight's losing moves come early enough that late move pruning
/// does not give them up first.
const LONE_KNIGHT: Line = ("8/8/8/8/4N3/8/8/K1k5 b - - 0 60", &["c1c2"]);
const LONE_KNIGHT_PAWN: Line = ("8/p7/8/8/4N3/8/8/K1k5 b - - 0 60", &["c1c2"]);

/// What the test expects of one rule in one state.
enum Cell {
    /// The node to ask, a similar node where the rules of chess settle nothing, and the score at
    /// the first. The rule must act at the similar node, which shows that it could have acted at
    /// the first.
    Row(Line, Line, Value),
    /// The rule can never act in this state.
    Never,
    /// The search is known to answer wrongly here, and the text says what its answer rests on. The
    /// test fails once the answer is right, so that this is then made a `Row`.
    Open(Line, Value, &'static str),
}

/// No arm may use a wildcard, so that a new rule or state does not compile until its cells are
/// written here.
fn cell(state: State, exit: Exit) -> Cell {
    use Exit::{
        CaptureProbe, Futility, LastPly, LateMove, LosingQuiet, Multicut, NullMove,
        QuiescenceStored, ReverseFutility, StandPat, Stored,
    };
    match state {
        State::Mated => match exit {
            // Multicut needs a legal table move, and a mated side has none.
            Multicut => Cell::Never,
            CaptureProbe => Cell::Row(MATED, MATED_HANGS, Value::Mated),
            LosingQuiet => Cell::Row(KNIGHT_MATED, KNIGHT_MATED_QUIET, Value::Mated),
            ReverseFutility | NullMove | Futility | LateMove | Stored | QuiescenceStored
            | StandPat | LastPly => Cell::Row(MATED, MATED_QUIET, Value::Mated),
        },
        State::Stalemated => match exit {
            // A side without a move has no capture to probe, no move to give up and no table move
            // to ask about.
            CaptureProbe | Multicut | Futility | LateMove | LosingQuiet => Cell::Never,
            ReverseFutility | NullMove | Stored | QuiescenceStored | StandPat | LastPly => {
                Cell::Row(STALEMATED, STALEMATE_FREE, Value::Drawn)
            }
        },
        State::Hundredth => match exit {
            CaptureProbe => Cell::Row(TAKE_100, TAKE, Value::Drawn),
            LosingQuiet => Cell::Row(KNIGHT_100, KNIGHT, Value::Drawn),
            Futility | LateMove => Cell::Row(PAWNS_100, PAWNS, Value::Drawn),
            ReverseFutility | NullMove | Multicut | Stored | QuiescenceStored | StandPat
            | LastPly => Cell::Row(QUEEN_100, QUEEN, Value::Drawn),
        },
        State::NinetyNinth => match exit {
            // A capture sets the half-move count back to zero, so a node with a capture to probe is
            // never decided by this rule.
            CaptureProbe => Cell::Never,
            Futility => Cell::Row(CAPTURE_99, CAPTURE, Value::Drawn),
            LateMove => Cell::Row(QUEEN_PAWN_99, QUEEN_PAWN, Value::AboveDraw),
            LosingQuiet => Cell::Row(KNIGHT_99, KNIGHT, Value::Drawn),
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
            LosingQuiet => Cell::Row(KNIGHT_REPEATED, KNIGHT_HALF, Value::Drawn),
            Futility | LateMove => Cell::Row(PAWNS_REPEATED, PAWNS_HALF, Value::Drawn),
            // The similar node must be the same position before it repeats, so that the table holds
            // an answer for it.
            Stored | QuiescenceStored => Cell::Row(QUEEN_REPEATED, QUEEN, Value::Drawn),
            ReverseFutility | NullMove | Multicut | StandPat | LastPly => {
                Cell::Row(QUEEN_REPEATED, QUEEN_HALF, Value::Drawn)
            }
        },
        State::Insufficient => match exit {
            CaptureProbe => Cell::Row(BISHOPS, BISHOPS_PAWN, Value::Drawn),
            LosingQuiet => Cell::Row(LONE_KNIGHT, LONE_KNIGHT_PAWN, Value::Drawn),
            Futility | LateMove => Cell::Row(BARE, BARE_PAWN, Value::Drawn),
            ReverseFutility | NullMove | Multicut | Stored | QuiescenceStored | StandPat
            | LastPly => Cell::Row(BISHOP, BISHOP_PAWN, Value::Drawn),
        },
    }
}

#[derive(Debug)]
struct Asked {
    score: Score,
    eval: Score,
    alpha: Score,
    beta: Score,
    ply: usize,
    nodes: u64,
    /// Must be in the order of [`ANSWERS`].
    counts: [u64; 8],
}

/// Chooses the depth, ply and window at which the rule would act, from the node's static
/// evaluation. For the rules that skip moves, alpha is just under the true score where they can
/// still act there, so that a move wrongly skipped shows as a score too low.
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
        // One point past where reverse futility returns, so that the null move is the first rule to
        // answer.
        Exit::NullMove => (1, Some(score::above(returned))),
        Exit::CaptureProbe => (
            HCE.unsigned(Tunable::ProbcutDepth),
            Some(score::raised_by(eval, 100)),
        ),
        // The window is open so that no other rule can answer first. Its beta is the singular beta,
        // the highest at which multicut can end the node.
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
        // One point below the alpha at which the futility margin skips moves, so that only the rule
        // asked about does.
        Exit::LateMove | Exit::LosingQuiet => (1, Some(futile)),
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

/// The moves are made as a search makes them, because a null move is refused straight after a FEN
/// and a repetition needs the earlier positions.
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
    // Stored one ply shallower than the node, so that the entry raises the singular question but
    // cannot end the node itself.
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
            search.see_quiet_skipped(),
            search.quiescence_table_cutoffs(),
        ],
    }
}

fn counted(rule: Exit, asked: &Asked) -> bool {
    ANSWERS
        .iter()
        .position(|&(_, counts)| counts == rule)
        .is_some_and(|i| asked.counts[i] > 0)
}

/// A rule with a count of its own shows there that it acted. The others show it by answering the
/// node without visiting any other.
fn fired(exit: Exit, first: &Asked, second: &Asked) -> bool {
    match exit {
        Exit::ReverseFutility
        | Exit::NullMove
        | Exit::CaptureProbe
        | Exit::Futility
        | Exit::LosingQuiet => counted(exit, first),
        // The node and its verification count as two nodes. A third shows that the verification
        // searched a move, so the cut does not rest on a margin alone.
        Exit::Multicut => counted(exit, first) && first.nodes > 2,
        Exit::LateMove => counted(exit, first) && !counted(Exit::Futility, first),
        Exit::Stored => first.nodes > 1 && second.nodes == 1 && second.score == first.score,
        Exit::QuiescenceStored => counted(exit, second),
        Exit::StandPat => first.nodes == 1 && first.score >= first.beta,
        Exit::LastPly => first.nodes == 1 && first.score == first.eval,
    }
}

/// With a null window the score only has to fall on the right side of alpha, but an open window or
/// a mate must give the exact score. `AboveDraw` can be checked only where alpha is at least the
/// draw.
fn agrees(asked: &Asked, value: Value) -> bool {
    let (value, exact) = match value {
        Value::Mated => (mated_in(asked.ply), true),
        Value::Drawn => (DRAW, asked.beta > score::above(asked.alpha)),
        Value::AboveDraw => return asked.alpha < DRAW || asked.score > asked.alpha,
    };
    (value > asked.alpha) == (asked.score > asked.alpha) && (!exact || asked.score == value)
}

/// Each rule is first asked at a similar node, to show that it does act there. At the node itself
/// the score must then be the one the rules of chess give, with no move given up.
#[test]
fn each_rule_answers_as_the_game_does_in_each_decided_state() {
    let mut wrong = Vec::new();
    for state in STATES {
        for exit in EXITS {
            let at = format!("{state:?} with {exit:?}");
            let shared = matches!(exit, Exit::Stored | Exit::QuiescenceStored);
            let skips = matches!(exit, Exit::Futility | Exit::LateMove | Exit::LosingQuiet);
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

/// Read from the source text, so that a count added to the search cannot be left out here.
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

/// A new count belongs in [`ANSWERS`] if it shows that a rule answered a node or gave up a move,
/// and otherwise in [`OTHERS`].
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
