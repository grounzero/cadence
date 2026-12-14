// SPDX-License-Identifier: GPL-3.0-or-later

//! A game: the rules that end it, its seed, its histories, its start and its record.

use std::process::Command;
use std::sync::atomic::AtomicBool;

use cadence_core::rng::Rng;
use cadence_core::{Move, generate_legal, parse_uci};
use cadence_engine::datagen;
use cadence_engine::datagen::game::{self, Ending, Outcome, Played, ending};
use cadence_engine::datagen::opening::{self, RANDOM_PLIES, WINDOW};
use cadence_engine::datagen::record::Record;
use cadence_engine::position::Position;
use cadence_engine::score::Score;
use cadence_engine::search::{Learned, Limits};
use cadence_engine::tt::Table;

use super::{extract, handmade, positions, records, run, table};
use crate::support::{self, board};

// Endings
// ---------------------------------------------------------------------------

#[test]
fn each_rule_ends_the_game_with_its_result() {
    let cases = [
        (
            "7k/6Q1/6K1/8/8/8/8/8 b - - 0 1",
            Ending::Mate,
            Outcome::White,
        ),
        (
            "8/8/8/8/8/6k1/6q1/7K w - - 0 1",
            Ending::Mate,
            Outcome::Black,
        ),
        (
            "7k/5Q2/6K1/8/8/8/8/8 b - - 0 1",
            Ending::Stalemate,
            Outcome::Draw,
        ),
        (
            "8/8/8/4k3/8/8/8/R3K3 w - - 100 80",
            Ending::FiftyMoves,
            Outcome::Draw,
        ),
        (
            "8/8/8/4k3/8/8/8/2B1K3 w - - 0 1",
            Ending::InsufficientMaterial,
            Outcome::Draw,
        ),
        // A mate on the hundredth quiet ply is a mate and not a draw.
        (
            "7k/6Q1/6K1/8/8/8/8/8 b - - 100 90",
            Ending::Mate,
            Outcome::White,
        ),
    ];
    for (fen, want, result) in cases {
        assert_eq!(ending(&board(fen)), Some((want, result)), "{fen}");
    }
    assert_eq!(ending(&board(cadence_core::START_FEN)), None);
}

#[test]
fn the_third_occurrence_ends_the_game_and_the_second_does_not() {
    let mut b = board(cadence_core::START_FEN);
    let shuffle = ["g1f3", "g8f6", "f3g1", "f6g8"];
    for round in 0..2 {
        for text in shuffle {
            assert_eq!(ending(&b), None, "round {round} before {text}");
            let m = parse_uci(&generate_legal(&b), text).expect("legal");
            b.play(m);
        }
    }
    assert_eq!(ending(&b), Some((Ending::Repetition, Outcome::Draw)));
}

// Reproducibility
// ---------------------------------------------------------------------------

#[test]
fn a_game_is_a_function_of_its_seed_and_number_alone() {
    let fresh = datagen::play(11, 3, &table());
    let dirty = table();
    let _ = datagen::play(11, 4, &dirty);
    assert_eq!(datagen::play(11, 3, &dirty), fresh);
    assert_ne!(datagen::play(12, 3, &dirty), fresh);
}

#[test]
fn a_game_from_a_position_ignores_what_the_table_held() {
    let fen = "r1bqkbnr/pppp1ppp/2n5/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R w KQkq - 2 3";
    let fresh = game::play(&mut Position::new(board(fen)), datagen::NODES, &table());
    let dirty = table();
    // The same game played deeper leaves entries for the very positions the game will reach.
    let _ = game::play(&mut Position::new(board(fen)), 4 * datagen::NODES, &dirty);
    assert_eq!(
        game::play(&mut Position::new(board(fen)), datagen::NODES, &dirty),
        fresh
    );
}

#[test]
fn a_run_is_the_same_file_at_any_thread_count() {
    let one = run(5, 6, 1);
    assert_eq!(run(5, 6, 3), one);
    let numbers: Vec<u64> = records(&one).iter().map(|r| r.number).collect();
    assert_eq!(numbers, (0..6).collect::<Vec<_>>());
    let first = std::str::from_utf8(&one).expect("utf-8").lines().next();
    assert_eq!(first, Some(datagen::provenance(5, 6).as_str()));
}

/// Each worker holds a stack and a table, so a huge count starts none for no games and one for one.
#[test]
fn a_huge_thread_count_starts_no_more_workers_than_games() {
    let empty = format!("{}\n", datagen::provenance(7, 0));
    assert_eq!(run(7, 0, 100_000), empty.as_bytes());
    assert_eq!(run(7, 1, 100_000), run(7, 1, 1));

    let out = Command::new(support::binary())
        .args(["datagen", "play", "--games", "0", "--seed", "7"])
        .args(["--threads", "100000"])
        .output()
        .expect("runs");
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, empty.as_bytes());
    let note = format!("is cut to {}", datagen::MAX_THREADS);
    let err = String::from_utf8(out.stderr).expect("utf-8");
    assert!(err.contains(&note), "{err}");
}

// Histories
// ---------------------------------------------------------------------------

/// Past the opening moves, so no reply is forced and the histories have quiet moves to learn from.
const OPEN_GAME: &str = "r1bqkbnr/pppp1ppp/2n5/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R w KQkq - 2 3";

/// A game searched move by move as the generator plays one, the table cleared at its start,
/// `learned` lent to every search where given, and `follow`'s moves played in place of the search's
/// own, since a generator's kept later root move is not one play's search chooses. Also returns
/// which tables the search held written after the first move, in the order `learned_written` gives.
fn by_hand(
    fen: &str,
    mut learned: Option<&mut Learned>,
    tt: &Table,
    follow: Option<&[Move]>,
) -> (Played, [bool; 3]) {
    tt.clear();
    let stop = AtomicBool::new(false);
    let limits = Limits {
        nodes: Some(datagen::NODES),
        ..Limits::default()
    };
    let mut search = support::search(limits, &stop, tt);
    if let Some(lent) = &mut learned {
        search.swap_learned(lent);
    }
    let mut pos = Position::new(board(fen));
    let mut moves = Vec::new();
    let mut first = [false; 3];
    let (ending, outcome) = loop {
        if let Some(end) = ending(&pos) {
            break end;
        }
        let best = search.run(&mut pos, &mut std::io::sink());
        if moves.is_empty() {
            first = search.learned_written();
        }
        moves.push((
            best,
            (search.completed_depth() > 0).then_some(search.score()),
        ));
        pos.play(
            follow
                .and_then(|line| line.get(moves.len() - 1).copied())
                .unwrap_or(best),
        );
    };
    if let Some(lent) = learned {
        search.swap_learned(lent);
    }
    let played = Played {
        moves,
        ending,
        outcome,
    };
    (played, first)
}

/// Each move's label and the game's end, which searches along the same line give alike whichever
/// move a stop plays.
fn labels(game: &Played) -> (Vec<Option<Score>>, Ending, Outcome) {
    let scores = game.moves.iter().map(|&(_, score)| score).collect();
    (scores, game.ending, game.outcome)
}

/// The first move is searched from empty tables either way, and every later one from what the
/// moves before it wrote, which the generator's game must match along its own line.
#[test]
fn a_games_searches_carry_one_set_of_histories_from_move_to_move() {
    let played = game::play(
        &mut Position::new(board(OPEN_GAME)),
        datagen::NODES,
        &table(),
    );
    let line: Vec<Move> = played.moves.iter().map(|&(m, _)| m).collect();
    let (lent, written) = by_hand(OPEN_GAME, Some(&mut Learned::new()), &table(), Some(&line));
    let (unlent, _) = by_hand(OPEN_GAME, None, &table(), Some(&line));
    assert!(
        written[0],
        "the first search wrote no quiet history for the second to start from"
    );
    assert_eq!(
        lent.moves[0], unlent.moves[0],
        "the first search did not start from empty tables"
    );
    assert_ne!(
        labels(&lent),
        labels(&unlent),
        "carrying the histories changed nothing, so this cannot tell carried from emptied"
    );
    assert_eq!(
        labels(&played),
        labels(&lent),
        "the generator's searches do not carry one set of histories through the game"
    );
}

/// A game played after another on the same table plays as a first game does, which an earlier
/// game's histories would change.
#[test]
fn each_game_starts_from_empty_histories() {
    let tt = table();
    let _ = game::play(
        &mut Position::new(board(cadence_core::START_FEN)),
        datagen::NODES,
        &tt,
    );
    let second = game::play(&mut Position::new(board(OPEN_GAME)), datagen::NODES, &tt);
    let line: Vec<Move> = second.moves.iter().map(|&(m, _)| m).collect();
    let (fresh, _) = by_hand(OPEN_GAME, Some(&mut Learned::new()), &table(), Some(&line));
    assert_eq!(
        labels(&second),
        labels(&fresh),
        "the second game did not play as a first game does"
    );

    let mut earlier = Learned::new();
    let _ = by_hand(cadence_core::START_FEN, Some(&mut earlier), &table(), None);
    let (leaked, _) = by_hand(OPEN_GAME, Some(&mut earlier), &table(), Some(&line));
    assert_ne!(
        labels(&leaked),
        labels(&fresh),
        "an earlier game's histories changed nothing, so this cannot tell"
    );
}

// Openings
// ---------------------------------------------------------------------------

#[test]
fn a_start_that_passes_is_inside_the_window_after_its_random_plies() {
    let tt = table();
    let mut rng = Rng::new(3);
    for _ in 0..12 {
        let (mut o, _) = opening::next(&mut rng, &tt);
        assert_eq!(o.plies.len(), RANDOM_PLIES);
        assert!(o.white < 960 && o.black < 960);
        assert_eq!(ending(&o.board), None);
        let score = game::probe(&mut o.board, opening::SCREEN_NODES, &table());
        let score = score.expect("a probe at the screen's count finishes depth 1");
        assert!(score.abs() <= WINDOW, "screened {score}");
    }
}

/// A search that cannot finish depth 1 leaves no score, never a 0 that reads as a balanced position.
#[test]
fn a_move_whose_search_did_not_finish_carries_no_score() {
    let start = || Position::new(board(cadence_core::START_FEN));
    let starved = game::play(&mut start(), 1, &table());
    assert_ne!(starved.moves, Vec::new(), "no move was played");
    let scored: Vec<_> = starved.moves.iter().filter(|(_, s)| s.is_some()).collect();
    assert_eq!(
        scored,
        [] as [&(Move, Option<i32>); 0],
        "scored at one node"
    );
    let fed = game::play(&mut start(), datagen::NODES, &table());
    assert!(fed.moves[0].1.is_some(), "no score at the full count");
}

// Records
// ---------------------------------------------------------------------------

/// A move with no score is spelled `none`, and reads back as itself.
#[test]
fn a_move_with_no_score_is_spelled_none_and_reads_back() {
    let mut record = datagen::play(1, 0, &table());
    record.moves[0].1 = None;
    let line = record.line();
    let spelled = format!("{}:none", record.moves[0].0.to_uci_chess960());
    assert!(line.contains(&spelled), "{line}");
    assert_eq!(Record::parse(&line).expect("parses"), record);
}

/// Extraction keeps no position whose move has no score, and counts it.
#[test]
fn extraction_keeps_no_position_for_a_move_with_no_score() {
    let mut record = datagen::play(1, 0, &table());
    for (_, s) in &mut record.moves {
        *s = None;
    }
    let file = format!("{}\n{}\n", handmade(1), record.line());
    let (train, _, stats) = extract(file.as_bytes(), 0);
    assert_eq!(positions(&train), [] as [&str; 0]);
    assert!(stats.no_score > 0, "no move counted");
    let total = stats.outside + stats.in_check + stats.noisy + stats.no_score + stats.mate;
    assert_eq!(total, stats.visited);
}

#[test]
fn a_record_reads_back_as_itself_and_replays_to_the_ending_it_names() {
    let file = run(9, 4, 2);
    let text = std::str::from_utf8(&file).expect("utf-8");
    for (line, record) in text.lines().skip(1).zip(records(&file)) {
        assert_eq!(record.line(), line);
        let mut b: Position = record.start();
        let moves: Vec<Move> = record
            .plies
            .iter()
            .copied()
            .chain(record.moves.iter().map(|&(m, _)| m))
            .collect();
        for m in moves {
            assert_eq!(ending(&b), None, "game {} ended early", record.number);
            b.play(m);
        }
        assert_eq!(ending(&b), Some((record.ending, record.outcome)));
    }
}

#[test]
fn a_malformed_record_is_refused() {
    let good = datagen::play(1, 0, &table()).line();
    assert!(Record::parse(&good).is_ok());
    let mut fields: Vec<String> = good.split(" | ").map(String::from).collect();
    fields[2] = format!("a1a1 {}", fields[2]);
    let bad_move = fields.join(" | ");
    for line in [
        "",
        "0 | 518 518",
        "0 | 960 518 |  |  | 1-0 mate | 0",
        "0 | 518 518 | e2e5 |  | 1-0 mate | 0",
        "0 | 518 518 |  | e2e4 |  | 0",
        "0 | 518 518 | a\u{e9}1 |  | 1-0 mate | 0",
        bad_move.as_str(),
    ] {
        assert!(Record::parse(line).is_err(), "{line}");
    }
}
