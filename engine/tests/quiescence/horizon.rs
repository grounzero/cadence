// SPDX-License-Identifier: GPL-3.0-or-later

//! Captures, standing pat, checks and promotions at the horizon.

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

/// The opponent's captures of it after a null move.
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

// ---------------------------------------------------------------------------
// Captures at the horizon
// ---------------------------------------------------------------------------

/// Each a piece defended once, taken by something bigger, with a quiet alternative available.
const LOSING_CAPTURES: &[(&str, &str)] = &[
    // Qxd5, a pawn defended by a pawn.
    ("6k1/8/4p3/3p4/8/8/8/3Q2K1 w - - 0 1", "d1d5"),
    // Rxe5, a knight defended by a bishop; the pawn keeps the recapture from leaving a dead draw.
    ("6k1/p1b5/8/4n3/8/8/8/4R1K1 w - - 0 1", "e1e5"),
    // Bxe5, a pawn defended by a knight; the pawn keeps the recapture from leaving a dead draw.
    ("6k1/p7/2n5/4p3/8/8/1B6/6K1 w - - 0 1", "b2e5"),
    // Nxe5, a pawn defended by a pawn.
    ("6k1/8/3p4/4p3/8/5N2/8/6K1 w - - 0 1", "f3e5"),
    // Qxf7+, a pawn defended by the king: the refutation is an evasion.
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

/// At depth one a static horizon takes the material; resolving captures sees the recapture.
#[test]
fn a_capture_refuted_by_an_immediate_recapture_is_not_played() {
    for (fen, bad) in LOSING_CAPTURES {
        for (fen, bad) in both_colours(fen, bad) {
            let mut b = support::position(&fen);
            let bad = mv(&b, &bad);
            // Standing pat bounds the side to move at the horizon, so the root never scores above
            // its best static reply.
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

/// Plus a decoy, a knight on the rim whose centralising move is the best the piece-square tables
/// see.
const ATTACKED_PIECES: &[(&str, PieceType)] = &[
    // The queen on d4 is attacked by the knight; Nb1-c3 is the decoy.
    ("6k1/8/2n5/8/3Q4/8/8/1N4K1 w - - 0 1", PieceType::Queen),
    // The rook on d5 is attacked by the bishop; the same decoy.
    ("6k1/1b6/8/3R4/8/8/8/1N4K1 w - - 0 1", PieceType::Rook),
];

#[test]
fn the_attacked_pieces_are_what_they_claim() {
    for (fen, pt) in ATTACKED_PIECES {
        for (fen, _) in both_colours(fen, "a1a1") {
            let mut b = support::position(&fen);
            assert!(en_prise(&mut b, *pt), "{fen}: the {pt:?} is not attacked");
            // A move after which it is safe exists, and so does one after
            // which it is not: the choice is real.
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

// ---------------------------------------------------------------------------
// Standing pat
// ---------------------------------------------------------------------------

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
        // The losing capture is refused by the exchange evaluation before it is searched, which the
        // section on losing captures gates.
        let _ = roots;
    }
}

/// Every root move is a king move, so every leaf keeps the root's pawns and the other side's
/// pieces, and a correction seeded at one leaf reaches every leaf in part. Each stand pat carries
/// its own leaf's sum of the three tables, so the score moves by exactly that.
#[test]
fn the_stand_pat_carries_the_correction_for_its_pawns_pieces_and_side() {
    for (fen, _) in both_colours(STAND_PAT, "a1a1") {
        let mut b = support::position(&fen);
        let leaf_side = b.side_to_move().flip();
        let first = generate_legal(&b).as_slice()[0];
        b.make_move(first);
        let seed = CorrectionKeys::of(&b);
        b.unmake_move(first);
        // Each update is the error left, so the seeded leaf's three tables settle near three
        // quarters of 100 between them, well inside the clamp on the sum.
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

/// Play builds its searches with `Search::new`, typed here as the default copy so this fails to
/// compile if it ever returns another. The side to move has no capture, so its stand-pat cut on a
/// window far below answers with beta.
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

/// Where no root move allows a capture or promotion, each leaf is one node, plus one for each root
/// move the null window searches twice. `root_re_searches` computes that term from the static
/// evaluations, so this pins the re-search rule as well as the cost of a quiet horizon.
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
        // The premise, checked: nothing noisy is available after any move.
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

/// Kiwipete has eight captures at the root and plenty below.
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

// ---------------------------------------------------------------------------
// Checks at the horizon
// ---------------------------------------------------------------------------

/// A side in check may not stand pat, so a mate in one is found at depth one.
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

/// Every evasion is a quiet king move after which the rook takes the queen. A horizon that stands
/// pat in check or answers only with captures scores Ra8+ as nothing.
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

/// Read from the table so a fit cannot move the score past the bar. Winning the queen scores about
/// a rook and missing it about minus the queen's margin over the rook.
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

// ---------------------------------------------------------------------------
// Promotions at the horizon
// ---------------------------------------------------------------------------

/// A horizon blind to promotions plays Rh7 and meets a queen. The only check, Rh8+, hangs the rook,
/// so a check cannot push the promotion out of sight.
const PROMOTION: &str = "6k1/6p1/8/8/2b5/7R/p7/6K1 w - - 0 1";

/// Whether every promotion the opponent has is met by a capture of the
/// promoted piece.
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
                // Answering the check comes before promoting; the only
                // check there is loses the rook to the king.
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
