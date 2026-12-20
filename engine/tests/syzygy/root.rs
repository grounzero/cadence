// SPDX-License-Identifier: GPL-3.0-or-later

//! A root ranked by the tables: what it reports, the counter, fastest wins, threads, five pieces.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_core::{Move, generate_legal, parse_uci};
use cadence_engine::position::Position;
use cadence_engine::score::{
    self, Score, TB_WIN, TB_WIN_IN_MAX_PLY, mate_in, mated_in, points, tb_loss_in, tb_win_in,
};
use cadence_engine::search::Limits;
use cadence_engine::syzygy::{Rank, Ranked, Tables, Wdl};

use super::{
    fixture_set, fixtures, line, loaded, scores, scores_after, scratch, spelled, wdl_only,
};
use crate::support::{self, Engine, board, table};

/// No move here mates or zeroes, so at a counter of 99 every win runs past the hundredth half-move:
/// a cursed win, still ranked above every draw.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_win_the_fifty_move_counter_forbids_ranks_as_no_win() {
    let tables = loaded(&fixtures());
    let mut fresh = board("8/8/8/3k4/8/8/7Q/K7 w - - 0 1");
    let ranked = tables.rank_root(&mut fresh, &[]).unwrap();
    assert_eq!(ranked.best, Rank::Win);
    assert!(ranked.decided);
    let mut late = board("8/8/8/3k4/8/8/7Q/K7 w - - 99 80");
    let ranked = tables.rank_root(&mut late, &[]).unwrap();
    assert_eq!(ranked.best, Rank::CursedWin);
    // A queen given away is a draw, which a cursed win still outranks.
    let hanging = parse_uci(&generate_legal(&late), "h2d6").unwrap();
    assert!(!ranked.moves.contains(&hanging));
}

/// The root keeps only its best rank, inside a `searchmoves` list where one is given.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn the_root_keeps_its_best_rank_within_the_list_it_is_given() {
    let tables = loaded(&fixtures());
    let mut b = board("8/8/8/8/8/8/1b2R3/K5k1 w - - 0 1");
    let legal = generate_legal(&b);
    let rxb2 = parse_uci(&legal, "e2b2").unwrap();
    let kxb2 = parse_uci(&legal, "a1b2").unwrap();
    let kb1 = parse_uci(&legal, "a1b1").unwrap();
    let ranked = tables.rank_root(&mut b, &[]).unwrap();
    assert_eq!(ranked.best, Rank::Win);
    assert!(ranked.moves.contains(&rxb2) && ranked.moves.contains(&kxb2));
    assert!(!ranked.moves.contains(&kb1));
    let ranked = tables.rank_root(&mut b, &[kb1]).unwrap();
    assert_eq!(ranked.moves, vec![kb1]);
}

/// The board keeps an en passant square after every double push, takers or not, and the crate is
/// handed it as it is, so a push with no capturer must still be ranked and not refused.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_double_push_with_no_capturer_is_ranked() {
    let tables = loaded(&fixtures());
    let mut b = board("k7/8/8/8/8/8/P7/K7 w - - 0 1");
    let a2a4 = parse_uci(&generate_legal(&b), "a2a4").unwrap();
    assert!(
        tables.rank_root(&mut b, &[]).is_some(),
        "the root is unranked"
    );
    let ranked = tables
        .rank_root(&mut b, &[a2a4])
        .expect("the push is ranked");
    assert_eq!(ranked.moves, vec![a2a4]);
}

/// With the ranking settled no node probes, and with distances missing every node after a zeroing
/// move does: either way the mate is found and reported as a mate, above the band.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_mate_outranks_a_tablebase_win() {
    let wdl_only = scratch(
        "wdl",
        &[
            "KBvK.rtbw",
            "KNvK.rtbw",
            "KPvK.rtbw",
            "KQvK.rtbw",
            "KRvK.rtbw",
            "KRvKB.rtbw",
        ],
    );
    let fen = "k7/8/1K6/8/8/8/7Q/8 w - - 0 1";
    for (dir, decided) in [(fixtures(), true), (wdl_only.display().to_string(), false)] {
        let tables = loaded(&dir);
        let mut b = board(fen);
        let ranked = tables.rank_root(&mut b, &[]).unwrap();
        assert_eq!(ranked.decided, decided, "{dir}");
        let stop = AtomicBool::new(false);
        let tt = table();
        let mut search = support::search(Limits::depth(4), &stop, &tt);
        search.set_root_filter(&ranked.moves);
        search.set_tables(&tables, ranked.decided);
        let best = search.run(&mut support::position(fen), &mut Vec::new());
        assert_eq!(Some(best), parse_uci(&generate_legal(&b), "h2h8"), "{dir}");
        assert_eq!(search.reported_score(), mate_in(1), "{dir}");
    }
    let _ = std::fs::remove_dir_all(wdl_only);
}

/// The score the last finished iteration prints from `fen` at `depth`, with the tables in `dir`.
fn reported_score(dir: &Path, fen: &str, depth: u32) -> String {
    let (scores, _) = scores(dir, fen, depth);
    scores
        .last()
        .cloned()
        .unwrap_or_else(|| panic!("{fen}: no info line"))
}

fn centipawns(score: &str) -> Score {
    score
        .strip_prefix("cp ")
        .and_then(|cp| cp.parse().ok())
        .map_or_else(|| panic!("not a centipawn score: {score}"), score::points)
}

/// A lone minor piece cannot mate, so the table reads a draw that the evaluation, a piece up, does
/// not; the root reports the table's 0.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_drawn_root_the_tables_rank_reports_a_draw() {
    let only = fixture_set("draw-report");
    for fen in [
        "8/8/8/4k3/8/8/2B5/4K3 w - - 0 1",
        "8/8/8/4k3/8/8/2N5/4K3 b - - 0 1",
    ] {
        assert_eq!(reported_score(&only, fen, 6), "cp 0", "{fen}");
    }
    let _ = std::fs::remove_dir_all(only);
}

/// A rook against a bare king is won and too long to mate out at depth 6, so the root reports the
/// table's win and the side being mated its loss, in the band and short of a mate.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_won_root_the_tables_rank_reports_the_table_s_win_and_a_lost_one_its_loss() {
    let only = fixture_set("win-report");
    let won = centipawns(&reported_score(&only, "8/8/8/3k4/8/8/8/R3K3 w - - 0 1", 6));
    assert!((TB_WIN_IN_MAX_PLY..=TB_WIN).contains(&won), "won: {won}");
    let lost = centipawns(&reported_score(&only, "8/8/8/3k4/8/8/8/R3K3 b - - 0 1", 6));
    assert!(
        (-TB_WIN..=-TB_WIN_IN_MAX_PLY).contains(&lost),
        "lost: {lost}"
    );
    let _ = std::fs::remove_dir_all(only);
}

/// A mate the search finds outranks the table's win, so a ranked root still reports it as a mate.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_mate_the_search_finds_at_a_ranked_root_is_reported_as_the_mate() {
    let only = fixture_set("mate-report");
    assert_eq!(
        reported_score(&only, "k7/8/1K6/8/8/8/7Q/8 w - - 0 1", 4),
        "mate 1"
    );
    let _ = std::fs::remove_dir_all(only);
}

/// At a counter of 99 no move here mates or zeroes, so every win runs past the hundredth half-move:
/// the WDL files alone must rank and report the draw the counter makes, for either side.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_wdl_only_root_at_the_counter_s_end_ranks_and_reports_the_draw() {
    let dir = wdl_only("counter-end");
    let tables = loaded(&dir.display().to_string());
    let fen = "8/8/8/3k4/8/8/7Q/K7 w - - 99 80";
    let mut b = board(fen);
    let ranked = tables.rank_root(&mut b, &[]).unwrap();
    assert!(!ranked.decided);
    assert_eq!(ranked.best, Rank::CursedWin);
    let hanging = parse_uci(&generate_legal(&b), "h2d6").unwrap();
    assert!(!ranked.moves.contains(&hanging));
    for fen in [fen, "8/8/8/3k4/8/8/7q/K7 w - - 99 80"] {
        let (scores, best) = scores(&dir, fen, 6);
        assert!(
            !scores.is_empty() && scores.iter().all(|s| s == "cp 0"),
            "{fen}: {scores:?}"
        );
        assert_ne!(best, "h2d6", "{fen}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// The fixtures' rook endings store rounded distances, so a move whose lands on the hundredth
/// half-move ranks above every move certain to be drawn or lost beyond it, for either side.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_rounded_distance_on_the_hundredth_half_move_outranks_the_certain_outcomes_beyond_it() {
    let only = fixture_set("rounded");
    let tables = loaded(&only.display().to_string());
    // Ra5 and Ke2 read 26 plies to zeroing and every other move 28.
    let won = "8/8/8/3k4/8/8/8/R3K3 w - - 73 80";
    let mut b = board(won);
    let ranked = tables.rank_root(&mut b, &[]).unwrap();
    assert_eq!(ranked.best, Rank::MaybeWin);
    let legal = generate_legal(&b);
    assert_eq!(ranked.moves.len(), 2, "{:?}", ranked.moves);
    for m in ["a1a5", "e1e2"] {
        assert!(ranked.moves.contains(&parse_uci(&legal, m).unwrap()), "{m}");
    }
    // Kb2 reads 17 plies to the rook side's zeroing and Ka2 11, so only Kb2 may hold.
    let lost = "8/8/8/8/8/8/8/K1rk4 w - - 82 80";
    let mut b = board(lost);
    let ranked = tables.rank_root(&mut b, &[]).unwrap();
    assert_eq!(ranked.best, Rank::MaybeLoss);
    assert_eq!(
        ranked.moves,
        vec![parse_uci(&generate_legal(&b), "a1b2").unwrap()]
    );
    for fen in [won, lost] {
        let score = reported_score(&only, fen, 6);
        let banded = score.starts_with("cp ") && {
            let cp = centipawns(&score);
            score::is_decisive(cp) && !score::is_mate(cp)
        };
        assert!(!banded, "{fen}: {score}");
    }
    let _ = std::fs::remove_dir_all(only);
}

/// A won root keeps only its fastest wins, here the two moves that read 26 plies to zeroing where
/// every other win reads 28, and a lost root keeps every losing move.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_won_root_keeps_only_its_fastest_wins_and_a_lost_root_every_loss() {
    let tables = loaded(&fixtures());
    let mut won = board("8/8/8/3k4/8/8/8/R3K3 w - - 0 1");
    let ranked = tables.rank_root(&mut won, &[]).unwrap();
    assert_eq!(ranked.best, Rank::Win);
    assert!(ranked.decided);
    let legal = generate_legal(&won);
    assert_eq!(ranked.moves.len(), 2, "{:?}", ranked.moves);
    for m in ["a1a5", "e1e2"] {
        assert!(ranked.moves.contains(&parse_uci(&legal, m).unwrap()), "{m}");
    }
    let mut lost = board("8/8/8/3k4/8/8/8/R3K3 b - - 0 1");
    let ranked = tables.rank_root(&mut lost, &[]).unwrap();
    assert_eq!(ranked.best, Rank::Loss);
    assert_eq!(ranked.moves.len(), generate_legal(&lost).len());
}

/// The position `moves` reach from `fen`, its history kept so a repetition reads as one.
fn replay(fen: &str, moves: &[Move]) -> Board {
    let mut b = board(fen);
    for &m in moves {
        b.make_move(m);
    }
    b
}

/// The engine's move at a fixed depth among the moves the root keeps, as `go` gives them.
fn engine_move(tables: &Tables, ranked: &Ranked, fen: &str, moves: &[Move]) -> Move {
    let stop = AtomicBool::new(false);
    let tt = table();
    let mut search = support::search(Limits::depth(6), &stop, &tt);
    search.set_root_filter(&ranked.moves);
    search.set_tables(tables, ranked.decided);
    search.run(&mut Position::new(replay(fen, moves)), &mut Vec::new())
}

/// Among the loser's best-ranked moves, the one that leaves the winner furthest from zeroing.
fn longest_resistance(tables: &Tables, game: &mut Board, moves: &[Move]) -> Move {
    let mut longest = None;
    for &m in moves {
        game.make_move(m);
        let plies = tables
            .probe_dtz(game)
            .expect("a distance after the loser's move");
        game.unmake_move(m);
        if longest.is_none_or(|(_, most)| plies > most) {
            longest = Some((m, plies));
        }
    }
    longest.expect("a move for the loser").0
}

/// Each won position is played out by the engine at a fixed depth against the tables' longest
/// resistance, and mated within the fifty-move rule. Each stretch between zeroing moves takes no
/// more plies than its distance at the start, and one more where a rounded distance wastes one.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_won_ending_is_converted_within_the_fifty_move_rule_making_progress_every_move() {
    let tables = loaded(&fixtures());
    for fen in [
        "8/8/8/3k4/8/8/7Q/K7 w - - 0 1",
        "8/8/8/3k4/8/8/7Q/K7 w - - 60 80",
        "8/8/8/3k4/8/8/8/R3K3 w - - 0 1",
        "4k3/8/4K3/4P3/8/8/8/8 w - - 0 1",
        "8/8/8/4k3/8/8/8/KBN5 w - - 0 1",
    ] {
        let mut moves: Vec<Move> = Vec::new();
        let mut stretch: Option<(i32, i32)> = None;
        loop {
            let mut game = replay(fen, &moves);
            if generate_legal(&game).is_empty() {
                assert!(game.in_check(), "{fen}: stalemate after {}", line(&moves));
                assert!(game.halfmove_clock() <= 100, "{fen}: {}", line(&moves));
                break;
            }
            assert!(moves.len() < 300, "{fen}: no mate in {}", line(&moves));
            let ranked = tables.rank_root(&mut game, &[]).unwrap();
            let winner = moves.len().is_multiple_of(2);
            let m = if winner {
                assert_eq!(ranked.best, Rank::Win, "{fen}: {}", line(&moves));
                assert!(ranked.decided, "{fen}");
                if stretch.is_none() {
                    stretch = Some((tables.probe_dtz(&game).unwrap(), 0));
                }
                engine_move(&tables, &ranked, fen, &moves)
            } else {
                longest_resistance(&tables, &mut game, &ranked.moves)
            };
            game.make_move(m);
            moves.push(m);
            if let Some((_, plies)) = stretch.as_mut() {
                *plies += 1;
            }
            let ended = game.halfmove_clock() == 0 || generate_legal(&game).is_empty();
            if winner && ended {
                let (distance, plies) = stretch.take().unwrap();
                assert!(
                    plies <= distance + 1,
                    "{fen}: {plies} plies from a distance of {distance} in {}",
                    line(&moves)
                );
            }
        }
    }
}

/// Part-way through the counter the WDL files cannot say whether a win outlasts it, so the root
/// reports the search's own score; at a zeroed counter, or through a zeroing move, the table's.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_wdl_only_root_reports_the_table_only_where_the_counter_leaves_it_exact() {
    let dir = wdl_only("counter-part");
    let won = centipawns(&reported_score(&dir, "8/8/8/3k4/8/8/8/R3K3 w - - 40 60", 6));
    assert!(won > points(0) && won < TB_WIN_IN_MAX_PLY, "won: {won}");
    let lost = centipawns(&reported_score(&dir, "8/8/8/3k4/8/8/8/R3K3 b - - 40 60", 6));
    assert!(
        lost < points(0) && lost > -TB_WIN_IN_MAX_PLY,
        "lost: {lost}"
    );
    for fen in [
        "8/8/8/3k4/8/8/8/R3K3 w - - 0 1",
        "8/8/8/8/8/8/1b2R3/K5k1 w - - 40 60",
    ] {
        let score = centipawns(&reported_score(&dir, fen, 6));
        assert!(
            (TB_WIN_IN_MAX_PLY..=TB_WIN).contains(&score),
            "{fen}: {score}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Every thread is given the primary's root filter and its probing, whether the tables rank the
/// root or the root is past the limit and only the search below it probes.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn every_search_thread_is_given_the_primary_s_filter_and_probing_with_tables() {
    let only = fixture_set("threads");
    let path = format!("setoption name SyzygyPath value {}", only.display());
    for (limit, probes) in [(7, false), (3, true)] {
        let limit = format!("setoption name SyzygyProbeLimit value {limit}");
        let (_, lines) = Engine::go_within(
            &[
                &path,
                &limit,
                "setoption name Threads value 3",
                "position fen 8/8/8/8/8/8/1b2R3/K5k1 w - - 0 1",
            ],
            "go depth 4",
            std::time::Duration::from_secs(20),
        );
        let given: Vec<&str> = lines
            .iter()
            .filter_map(|l| l.strip_prefix("info string search thread "))
            .filter_map(|l| l.split_once(" given ").map(|(_, g)| g))
            .collect();
        assert_eq!(given.len(), 3, "{lines:?}");
        assert!(given.iter().all(|g| *g == given[0]), "{given:?}");
        assert!(
            given[0].ends_with(&format!(" probes {probes}")),
            "{given:?}"
        );
        // A ranked root keeps its two captures; past the limit the root is unfiltered.
        assert_eq!(given[0].contains(" filter [] "), probes, "{given:?}");
    }
    let _ = std::fs::remove_dir_all(only);
}

/// `searchmoves` narrows the tables' ranking too, so a won root searched only through moves that
/// draw reports the draw and plays one of them.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn searchmoves_with_tables_ranks_and_reports_only_the_moves_named() {
    let only = fixture_set("searchmoves");
    let fen = "8/8/8/8/8/8/1b2R3/K5k1 w - - 0 1";
    let mut b = board(fen);
    let legal = generate_legal(&b);
    let named = [
        parse_uci(&legal, "a1b1").unwrap(),
        parse_uci(&legal, "a1a2").unwrap(),
    ];
    let tables = loaded(&only.display().to_string());
    assert_eq!(tables.rank_root(&mut b, &[]).unwrap().best, Rank::Win);
    assert_eq!(tables.rank_root(&mut b, &named).unwrap().best, Rank::Draw);
    let (scores, best) = scores_after(&only, &[], fen, "go depth 6 searchmoves a1b1 a1a2");
    assert_eq!(
        scores.last().map(String::as_str),
        Some("cp 0"),
        "{scores:?}"
    );
    assert!(["a1b1", "a1a2"].contains(&best.as_str()), "{best}");
    let _ = std::fs::remove_dir_all(only);
}

/// `go mate` stops on the mate the search finds at a ranked root and reports it as the mate, and a
/// lost root the search finds mated reports the mate against it.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_ranked_root_reports_a_mate_for_either_side_under_go_mate_or_depth() {
    let only = fixture_set("mates");
    let (scores, best) = scores_after(&only, &[], "k7/8/1K6/8/8/8/7Q/8 w - - 0 1", "go mate 1");
    assert_eq!(
        scores.last().map(String::as_str),
        Some("mate 1"),
        "{scores:?}"
    );
    assert_eq!(best, "h2h8");
    let (scores, _) = scores_after(&only, &[], "k7/8/2K5/8/8/8/7Q/8 b - - 0 1", "go depth 8");
    let last = scores.last().cloned().unwrap_or_default();
    assert!(last.starts_with("mate -"), "{scores:?}");
    let _ = std::fs::remove_dir_all(only);
}

/// Past the probe limit the root is not ranked, and a win the search reads from a table below it is
/// printed as the band's large centipawn score, short of a mate.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn an_unranked_root_prints_a_table_win_found_below_it_in_the_band() {
    let only = fixture_set("unranked");
    let (scores, _) = scores_after(
        &only,
        &["setoption name SyzygyProbeLimit value 3"],
        "8/8/8/8/8/8/1b2R3/K5k1 w - - 0 1",
        "go depth 6",
    );
    let won = centipawns(scores.last().expect("a score"));
    assert!((TB_WIN_IN_MAX_PLY..=TB_WIN).contains(&won), "{scores:?}");
    let _ = std::fs::remove_dir_all(only);
}

/// A root whose budget is spent before its first probe is not ranked: the search answers alone,
/// with a legal move and its own score rather than the table's.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_root_with_no_time_left_is_not_probed() {
    let only = fixture_set("no-time");
    let fen = "8/8/8/3k4/8/8/8/R3K3 w - - 0 1";
    let (scores, best) = scores_after(&only, &[], fen, "go movetime 0");
    let last = centipawns(scores.last().expect("a score"));
    assert!(!score::is_decisive(last), "{scores:?}");
    assert!(
        parse_uci(&generate_legal(&board(fen)), &best).is_some(),
        "{best}"
    );
    let _ = std::fs::remove_dir_all(only);
}

/// The ranking asks before each probe and stops at the first no, so a stop or a spent budget waits
/// for one probe at most rather than for every move the root has.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn the_root_ranking_stops_between_probes_when_told() {
    let tables = loaded(&fixtures());
    let mut b = board("8/8/8/3k4/8/8/8/R3K3 w - - 0 1");
    let asked = std::cell::Cell::new(0);
    let go_on = || {
        asked.set(asked.get() + 1);
        asked.get() <= 3
    };
    assert!(tables.rank_root_while(&mut b, &[], &go_on).is_none());
    assert_eq!(asked.get(), 4);
    assert!(tables.rank_root_while(&mut b, &[], &|| true).is_some());
}

/// A drawn rank reads 0 whatever the search found, and a won or lost one the table's score unless
/// the search found a mate for the side the table says wins.
#[test]
fn a_ranked_root_reports_the_table_s_verdict_unless_the_search_mated() {
    for rank in [Rank::Draw, Rank::CursedWin, Rank::BlessedLoss] {
        assert_eq!(rank.reported(points(304)), points(0));
        assert_eq!(rank.reported(mate_in(3)), points(0));
    }
    assert_eq!(Rank::Win.reported(points(517)), tb_win_in(1));
    assert_eq!(Rank::Win.reported(mate_in(3)), mate_in(3));
    assert_eq!(Rank::Win.reported(mated_in(2)), tb_win_in(1));
    assert_eq!(Rank::Loss.reported(points(-517)), tb_loss_in(1));
    assert_eq!(Rank::Loss.reported(mated_in(2)), mated_in(2));
    assert_eq!(Rank::Loss.reported(mate_in(3)), tb_loss_in(1));
}

/// A five-piece pawn ending where each king move wins and the e-pawn's push draws. At a counter of
/// 89 only the wins ten plies from zeroing still end inside the hundredth half-move.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_five_piece_pawn_ending_keeps_only_the_wins_its_counter_allows() {
    let tables = loaded(&fixtures());
    let mut fresh = board("8/8/2k5/3pP3/3P4/8/8/4K3 w - - 0 1");
    assert_eq!(tables.probe_wdl(&fresh), Some(Wdl::Win));
    assert_eq!(tables.probe_dtz(&fresh), Some(11));
    let fastest = ["e1d2", "e1e2", "e1f2"];
    let ranked = tables.rank_root(&mut fresh, &[]).expect("a ranked root");
    assert_eq!(ranked.best, Rank::Win);
    assert_eq!(spelled(&ranked.moves), fastest);
    let mut late = board("8/8/2k5/3pP3/3P4/8/8/4K3 w - - 89 60");
    let ranked = tables.rank_root(&mut late, &[]).expect("a ranked root");
    assert!(
        matches!(ranked.best, Rank::Win | Rank::MaybeWin),
        "{:?}",
        ranked.best
    );
    assert_eq!(spelled(&ranked.moves), fastest);
    let legal = generate_legal(&fresh);
    for king in ["e1d1", "e1d2", "e1e2", "e1f1", "e1f2"] {
        let m = parse_uci(&legal, king).unwrap();
        let fresh_rank = tables
            .rank_root(&mut fresh, &[m])
            .expect("a ranked move")
            .best;
        assert_eq!(fresh_rank, Rank::Win, "{king}");
        let late_rank = tables
            .rank_root(&mut late, &[m])
            .expect("a ranked move")
            .best;
        let allowed = matches!(late_rank, Rank::Win | Rank::MaybeWin);
        assert_eq!(allowed, fastest.contains(&king), "{king}: {late_rank:?}");
    }
}

/// Black's last move was d7d5, so e5 takes en passant, and that wins as e6 does; without the square
/// only e6 wins.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn an_en_passant_capture_in_a_five_piece_ending_is_ranked() {
    let tables = loaded(&fixtures());
    let mut with = board("8/8/8/3pP3/5k2/8/P7/7K w - d6 0 1");
    assert_eq!(tables.probe_wdl(&with), Some(Wdl::Win));
    let ranked = tables.rank_root(&mut with, &[]).expect("a ranked root");
    assert_eq!(ranked.best, Rank::Win);
    assert_eq!(spelled(&ranked.moves), ["e5d6", "e5e6"]);
    let mut without = board("8/8/8/3pP3/5k2/8/P7/7K w - - 0 1");
    let ranked = tables.rank_root(&mut without, &[]).expect("a ranked root");
    assert_eq!(spelled(&ranked.moves), ["e5e6"]);
}

/// Every quiet move into a loss is ranked at the counters putting its end a ply inside, on and a
/// ply past the hundredth half-move. A rounded distance on it may be a ply longer, so it ranks
/// below a certain win, and these five-piece tables must store at least one.
#[test]
#[ignore = "reads the Syzygy fixtures from CADENCE_SYZYGY_PATH"]
fn a_rounded_five_piece_distance_on_the_hundredth_half_move_is_not_a_certain_win() {
    let tables = loaded(&fixtures());
    let mut rounded = 0;
    for root in [
        "8/8/8/4k3/8/8/r7/RR2K3 w - -",
        "8/8/2k5/3pP3/3P4/8/8/4K3 w - -",
        "8/8/1k6/8/pP6/P7/8/1K6 w - -",
    ] {
        let mut start = board(&format!("{root} 0 1"));
        for m in generate_legal(&start).iter() {
            start.make_move(m);
            let quiet = start.halfmove_clock() > 0 && !generate_legal(&start).is_empty();
            let Some(found) = tables.probe_dtz(&start) else {
                panic!("{root} {m:?}: no distance");
            };
            start.unmake_move(m);
            let plies = found.unsigned_abs();
            if !quiet || found >= 0 || plies > 98 {
                continue;
            }
            let rank_at = |end: u32| {
                let mut b = board(&format!("{root} {} 1", end - plies - 1));
                tables.rank_root(&mut b, &[m]).expect("a ranked move").best
            };
            assert_eq!(rank_at(99), Rank::Win, "{root} {m:?}");
            assert_eq!(rank_at(101), Rank::CursedWin, "{root} {m:?}");
            match rank_at(100) {
                Rank::Win => {}
                Rank::MaybeWin => rounded += 1,
                other => panic!("{root} {m:?}: {other:?}"),
            }
        }
    }
    assert!(rounded > 0, "no quiet move read a rounded distance");
}
