// SPDX-License-Identifier: GPL-3.0-or-later

//! The horizon is where the main search ends and the quiescence search takes over. These positions
//! have a capture, a check or a promotion just past it.

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_core::{Move, PieceType, START_FEN, generate_legal, generate_noisy};
use cadence_engine::correction_history::CorrectionKeys;
use cadence_engine::eval;
use cadence_engine::position::Position;
use cadence_engine::score::{self, Score, mate_in, points};
use cadence_engine::search::{Learned, Limits, Play, Search, Settings};
use cadence_engine::tune::Tunables;

use super::{
    STAND_PAT, best_static_reply, both_colours, captures, loses_material_to_a_recapture, mv,
    root_re_searches,
};
use crate::support::{self, searched as search, table};

fn captures_of(b: &Board, pt: PieceType) -> Vec<Move> {
    captures(b)
        .into_iter()
        .filter(|m| {
            !m.is_en_passant() && b.piece_at(m.to_sq()).is_some_and(|p| p.piece_type() == pt)
        })
        .collect()
}

/// Passes the move, to see what the opponent could take.
fn en_prise(b: &mut Position, pt: PieceType) -> bool {
    b.make_null_move();
    let hit = !captures_of(b, pt).is_empty();
    b.unmake_null_move();
    hit
}

fn has_a_move_allowing_no_capture(b: &mut Position) -> bool {
    let legal = generate_legal(b);
    legal.iter().any(|m| {
        b.make_move(m);
        let none = captures(b).is_empty();
        b.unmake_move(m);
        none
    })
}

/// In each a piece defended once can be taken by something worth more, and there is a quiet move to
/// play instead.
const LOSING_CAPTURES: &[(&str, &str)] = &[
    // Qxd5, a pawn defended by a pawn.
    ("6k1/8/4p3/3p4/8/8/8/3Q2K1 w - - 0 1", "d1d5"),
    // Rxe5, a knight defended by a bishop. Without Black's pawn, the recapture would leave too
    // little material to mate and so a draw.
    ("6k1/p1b5/8/4n3/8/8/8/4R1K1 w - - 0 1", "e1e5"),
    // Bxe5, a pawn defended by a knight. Black's other pawn is there for the same reason.
    ("6k1/p7/2n5/4p3/8/8/1B6/6K1 w - - 0 1", "b2e5"),
    // Nxe5, a pawn defended by a pawn.
    ("6k1/8/3p4/4p3/8/5N2/8/6K1 w - - 0 1", "f3e5"),
    // Qxf7+, a pawn defended by the king, so the recapture is also the answer to a check.
    ("6k1/5p2/8/7Q/8/8/8/6K1 w - - 0 1", "h5f7"),
];

#[test]
fn the_losing_captures_are_what_they_claim() {
    for (fen, bad) in LOSING_CAPTURES {
        for (fen, bad) in both_colours(fen, bad) {
            let mut b = support::position(&fen);
            let bad = mv(&b, &bad);
            assert!(
                loses_material_to_a_recapture(&mut b, bad),
                "{fen}: {bad:?} is not refuted by a recapture"
            );
            assert!(
                has_a_move_allowing_no_capture(&mut b),
                "{fen}: no quiet alternative"
            );
        }
    }
}

/// A search that only evaluated the position at depth 1 would take the piece, because it would not
/// see the recapture.
#[test]
fn a_capture_refuted_by_an_immediate_recapture_is_not_played() {
    for (fen, bad) in LOSING_CAPTURES {
        for (fen, bad) in both_colours(fen, bad) {
            let mut b = support::position(&fen);
            let bad = mv(&b, &bad);
            // After a root move that gives no check the other side may decline to capture, so that
            // move scores no more than its static evaluation. A move that gives check is searched a
            // reply further, and here none of those scores more than `ceiling` either.
            let ceiling = best_static_reply(&mut b);
            for depth in 1..=3 {
                let r = search(&mut b, Limits::depth(depth));
                assert_ne!(r.best, bad, "{fen}: depth {depth} played {bad:?}");
                if depth == 1 {
                    assert!(
                        r.score <= ceiling,
                        "{fen}: depth 1 scores {} above the best static reply {ceiling}",
                        r.score
                    );
                }
            }
        }
    }
}

/// Each also has a knight on the edge of the board, whose move to the centre gains the most on the
/// piece-square tables, to tempt the search away from saving the attacked piece.
const ATTACKED_PIECES: &[(&str, PieceType)] = &[
    // The knight attacks the queen on d4, and Nc3 is the tempting move.
    ("6k1/8/2n5/8/3Q4/8/8/1N4K1 w - - 0 1", PieceType::Queen),
    // The bishop attacks the rook on d5, and Nc3 is the tempting move again.
    ("6k1/1b6/8/3R4/8/8/8/1N4K1 w - - 0 1", PieceType::Rook),
];

#[test]
fn the_attacked_pieces_are_what_they_claim() {
    for (fen, pt) in ATTACKED_PIECES {
        for (fen, _) in both_colours(fen, "a1a1") {
            let mut b = support::position(&fen);
            assert!(en_prise(&mut b, *pt), "{fen}: the {pt:?} is not attacked");
            // Some moves save the piece and some do not, so there is a real choice to make.
            let mut safe = 0;
            let mut unsafe_ = 0;
            for m in generate_legal(&b).iter() {
                b.make_move(m);
                if captures_of(&b, *pt).is_empty() {
                    safe += 1;
                } else {
                    unsafe_ += 1;
                }
                b.unmake_move(m);
            }
            assert!(
                safe > 0 && unsafe_ > 0,
                "{fen}: {safe} safe, {unsafe_} unsafe"
            );
        }
    }
}

#[test]
fn a_piece_attacked_at_the_root_is_not_left_to_be_taken() {
    for (fen, pt) in ATTACKED_PIECES {
        for (fen, _) in both_colours(fen, "a1a1") {
            let mut b = support::position(&fen);
            for depth in 1..=3 {
                let r = search(&mut b, Limits::depth(depth));
                b.make_move(r.best);
                let taken = captures_of(&b, *pt);
                b.unmake_move(r.best);
                assert!(
                    taken.is_empty(),
                    "{fen}: depth {depth} played {:?} and the {pt:?} is taken by {taken:?}",
                    r.best
                );
            }
        }
    }
}

#[test]
fn the_stand_pat_position_is_what_it_claims() {
    for (fen, _) in both_colours(STAND_PAT, "a1a1") {
        let mut b = support::position(&fen);
        let legal = generate_legal(&b);
        assert!(legal.len() > 1, "{fen}: {} moves", legal.len());
        for m in legal.iter() {
            assert!(!m.is_capture(), "{fen}: {m:?} is a capture");
            b.make_move(m);
            let caps = captures(&b);
            assert_eq!(caps.len(), 1, "{fen}: after {m:?}, captures {caps:?}");
            assert!(
                loses_material_to_a_recapture(&mut b, caps[0]),
                "{fen}: after {m:?}, {:?} does not lose material",
                caps[0]
            );
            b.unmake_move(m);
        }
    }
}

#[test]
fn a_losing_capture_is_never_forced_on_the_side_to_move_at_the_horizon() {
    for (fen, _) in both_colours(STAND_PAT, "a1a1") {
        let mut b = support::position(&fen);
        let expected = best_static_reply(&mut b);
        let roots = generate_legal(&b).len() as u64;
        let r = search(&mut b, Limits::depth(1));
        assert_eq!(r.score, expected, "{fen}: score {}", r.score);
        // The node count is checked by
        // `a_losing_capture_at_the_horizon_is_refused_without_being_searched`, and not here.
        let _ = roots;
    }
}

/// Every root move is a king move, so the positions after them share their pawns and the other
/// side's pieces, and a correction learned in one of them reaches them all in part. Each must add
/// its own sum of the three correction tables.
#[test]
fn the_stand_pat_carries_the_correction_for_its_pawns_pieces_and_side() {
    for (fen, _) in both_colours(STAND_PAT, "a1a1") {
        let mut b = support::position(&fen);
        let leaf_side = b.side_to_move().flip();
        let first = generate_legal(&b).as_slice()[0];
        b.make_move(first);
        let seed = CorrectionKeys::of(&b);
        b.unmake_move(first);
        // Each update gives only the error that is left, so the three tables together settle near
        // three quarters of 100, well inside the limit on their sum.
        let mut learned = Learned::new();
        for _ in 0..1_000 {
            let left = 100 - learned.corrhist_mut().correction(&seed, leaf_side);
            learned
                .corrhist_mut()
                .update(&Tunables::HCE, &seed, leaf_side, left, 64);
        }
        let mut expected = points(i32::MIN);
        let mut corrections = Vec::new();
        for m in generate_legal(&b).iter() {
            b.make_move(m);
            let correction = learned
                .corrhist_mut()
                .correction(&CorrectionKeys::of(&b), leaf_side);
            corrections.push(correction);
            expected = expected.max(-(score::raised_by(eval::evaluate(&b), correction)));
            b.unmake_move(m);
        }
        assert!(
            corrections.iter().all(|&c| c > 0),
            "{fen}: the seed did not reach every leaf: {corrections:?}"
        );
        assert!(
            corrections.iter().any(|&c| c != corrections[0]),
            "{fen}: every leaf read one correction, so the mover's pieces were not read"
        );
        let stop = AtomicBool::new(false);
        let tt = table();
        let mut s = support::search(Limits::depth(1), &stop, &tt);
        s.swap_learned(&mut learned);
        s.run(&mut b, &mut Vec::new());
        s.swap_learned(&mut learned);
        assert_eq!(
            s.reported_score(),
            expected,
            "{fen}: each leaf's stand pat is its evaluation plus its own correction"
        );
    }
}

/// The type is written out so that this does not compile if `Search::new` ever returns another copy
/// of the search. The side to move has no capture and stands far above beta, so play's copy must
/// answer with beta and not with the evaluation.
#[test]
fn play_s_search_is_the_default_copy_and_its_stand_pat_cut_answers_with_beta() {
    const _: () = assert!(!<Play as Settings>::SOFT_STAND_PAT);
    let stop = AtomicBool::new(false);
    let tt = table();
    for (fen, _) in both_colours(STAND_PAT, "a1a1") {
        let mut b = support::position(&fen);
        assert!(
            generate_noisy(&b).is_empty(),
            "{fen}: the side to move has a capture"
        );
        let beta = score::lowered_by(eval::evaluate(&b), 100);
        let mut s: Search<'_, Play> = Search::new(&stop, &tt);
        assert_eq!(
            s.node_window(&mut b, 0, 1, score::below(beta), beta),
            beta,
            "{fen}"
        );
    }
}

/// Where no root move gives check or allows a capture or a promotion, the count is exact: the root,
/// each root move, and one more for each move searched twice. So this also tests when a root move
/// is searched again.
#[test]
fn a_quiet_horizon_costs_one_node_per_leaf_and_scores_the_static_evaluation() {
    let mut fens = vec![START_FEN.to_string()];
    fens.extend(
        support::dfrc_arrays()
            .into_iter()
            .take(6)
            .map(|(_, _, f)| f),
    );
    for fen in fens {
        let mut b = support::position(&fen);
        let legal = generate_legal(&b);
        // The count holds only if nothing noisy can be played after any root move.
        for m in legal.iter() {
            b.make_move(m);
            let noisy: Vec<Move> = generate_legal(&b).iter().filter(|m| m.is_noisy()).collect();
            assert!(noisy.is_empty(), "{fen}: after {m:?}, noisy {noisy:?}");
            b.unmake_move(m);
        }
        let expected = best_static_reply(&mut b);
        let re_searched = root_re_searches(&mut b);
        let r = search(&mut b, Limits::depth(1));
        assert_eq!(r.nodes, 1 + legal.len() as u64 + re_searched, "{fen}");
        assert_eq!(r.score, expected, "{fen}");
    }
}

/// The Kiwipete position has eight captures at the root and many more after each move, so the
/// quiescence search must add nodes.
#[test]
fn a_noisy_horizon_is_searched_below_depth_one() {
    let fen = support::standard_fen("kiwipete");
    let mut b = support::position(&fen);
    let roots = generate_legal(&b).len() as u64;
    let r = search(&mut b, Limits::depth(1));
    assert_eq!(r.depth, 1);
    assert!(
        r.nodes > 1 + roots,
        "{} nodes for {roots} root moves",
        r.nodes
    );
}

/// A side in check may not stand on its evaluation and must find a reply, which is how the mate is
/// seen at depth 1.
#[test]
fn mate_in_one_is_found_at_depth_one() {
    for (fen, key) in both_colours("7k/8/6K1/8/8/8/8/1R6 w - - 0 1", "b1b8") {
        let mut b = support::position(&fen);
        let key = mv(&b, &key);
        let r = search(&mut b, Limits::depth(1));
        assert_eq!(r.best, key, "{fen}: played {:?}", r.best);
        assert_eq!(r.score, mate_in(1), "{fen}: score {}", r.score);
        assert_eq!(score::uci(r.score), "mate 1", "{fen}");
        assert_eq!(r.pv, vec![key], "{fen}: pv {:?}", r.pv);
    }
}

/// After Ra8+ Black has only quiet king moves, and the rook then takes the queen. The check is
/// extended, so the main search tries the king moves and the quiescence search only has to take the
/// queen.
const SKEWER: &str = "4k2q/8/8/8/8/8/8/R5K1 w - - 0 1";

#[test]
fn the_skewer_is_what_it_claims() {
    for (fen, key) in both_colours(SKEWER, "a1a8") {
        let mut b = support::position(&fen);
        let key = mv(&b, &key);
        b.make_move(key);
        assert!(b.in_check(), "{fen}: {key:?} is not check");
        let evasions = generate_legal(&b);
        assert_eq!(
            evasions.len(),
            3,
            "{fen}: evasions {:?}",
            evasions.as_slice()
        );
        for e in evasions.iter() {
            assert!(!e.is_capture(), "{fen}: evasion {e:?} is a capture");
            b.make_move(e);
            assert_eq!(
                captures_of(&b, PieceType::Queen).len(),
                1,
                "{fen}: after {e:?}, no capture of the queen"
            );
            b.unmake_move(e);
        }
        b.unmake_move(key);
    }
}

/// Worked out from the weights, so that fitting them again cannot move the score past it. Winning
/// the queen scores about a rook, and missing it about minus the difference between a queen and a
/// rook.
fn half_a_rook() -> Score {
    let rook = PieceType::Rook.index();
    let table = &eval::WEIGHTS[eval::PST + 64 * rook..eval::PST + 64 * rook + 64];
    let squares: i32 = table.iter().map(|w| w.eg).sum();
    let value = eval::WEIGHTS[eval::MATERIAL + rook].eg + squares / 64;
    points(value / 2)
}

#[test]
fn a_check_at_the_horizon_is_answered_with_every_evasion() {
    let bar = half_a_rook();
    for (fen, key) in both_colours(SKEWER, "a1a8") {
        let mut b = support::position(&fen);
        let key = mv(&b, &key);
        for depth in 1..=2 {
            let r = search(&mut b, Limits::depth(depth));
            assert_eq!(r.best, key, "{fen}: depth {depth} played {:?}", r.best);
            assert!(
                r.score > bar,
                "{fen}: depth {depth} scores {} against {bar}",
                r.score
            );
        }
    }
}

/// Black is about to promote on a1, and only some of White's moves let White take the new piece.
/// The only check, Rh8+, loses the rook, so a check cannot put the promotion out of sight.
const PROMOTION: &str = "6k1/6p1/8/8/2b5/7R/p7/6K1 w - - 0 1";

fn every_promotion_is_captured(b: &mut Position) -> bool {
    let promotions: Vec<Move> = generate_legal(b)
        .iter()
        .filter(|m| m.is_promotion())
        .collect();
    !promotions.is_empty()
        && promotions.iter().all(|&p| {
            b.make_move(p);
            let met = captures(b).iter().any(|c| c.to_sq() == p.to_sq());
            b.unmake_move(p);
            met
        })
}

#[test]
fn the_promotion_position_is_what_it_claims() {
    for (fen, _) in both_colours(PROMOTION, "a1a1") {
        let mut b = support::position(&fen);
        let mut covered = 0;
        let mut open = 0;
        let mut checks = 0;
        for m in generate_legal(&b).iter() {
            b.make_move(m);
            if b.in_check() {
                // Black must answer the check before it can promote, and the check costs White the
                // rook.
                checks += 1;
                assert_eq!(
                    captures_of(&b, PieceType::Rook).len(),
                    1,
                    "{fen}: the check {m:?} does not hang the rook"
                );
            } else {
                let promotions = generate_legal(&b)
                    .iter()
                    .filter(|m| m.is_promotion())
                    .count();
                assert!(promotions > 0, "{fen}: after {m:?} no promotion");
                if every_promotion_is_captured(&mut b) {
                    covered += 1;
                } else {
                    open += 1;
                }
            }
            b.unmake_move(m);
        }
        assert_eq!(checks, 1, "{fen}: {checks} checks");
        assert!(
            covered > 0 && open > 0,
            "{fen}: {covered} covered, {open} open"
        );
    }
}

#[test]
fn a_promotion_at_the_horizon_is_seen() {
    for (fen, _) in both_colours(PROMOTION, "a1a1") {
        let mut b = support::position(&fen);
        for depth in 1..=2 {
            let r = search(&mut b, Limits::depth(depth));
            b.make_move(r.best);
            let met = !b.in_check() && every_promotion_is_captured(&mut b);
            b.unmake_move(r.best);
            assert!(met, "{fen}: depth {depth} played {:?}", r.best);
        }
    }
}
