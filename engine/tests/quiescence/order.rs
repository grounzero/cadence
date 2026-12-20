// SPDX-License-Identifier: GPL-3.0-or-later

//! The order the noisy moves and the check evasions are tried in.

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_core::types::PromoPiece;
use cadence_core::{Move, PieceType, generate_legal};
use cadence_engine::picker::{capture_key, noisy_key, sort_noisy};
use cadence_engine::search::Limits;

use super::{DEFENDED_BLOCKER, both_colours, loses_material_to_a_recapture, mv};
use crate::support::{self, board, searched as search, table};
use cadence_engine::score::points;

// ---------------------------------------------------------------------------
// The order the noisy moves are tried in
// ---------------------------------------------------------------------------

/// Pawn, knight, bishop, rook, queen, the king an attacker only. The quiescence sort reads this
/// key, so its order is part of what the bench number depends on.
#[test]
fn the_capture_key_ranks_the_victim_first_and_the_attacker_second() {
    let victims = [
        PieceType::Pawn,
        PieceType::Knight,
        PieceType::Bishop,
        PieceType::Rook,
        PieceType::Queen,
    ];
    let attackers = [
        PieceType::Pawn,
        PieceType::Knight,
        PieceType::Bishop,
        PieceType::Rook,
        PieceType::Queen,
        PieceType::King,
    ];
    // A more valuable victim beats a less valuable one whoever takes it.
    for (i, &v) in victims.iter().enumerate() {
        for &w in &victims[..i] {
            for &a in &attackers {
                for &b in &attackers {
                    assert!(
                        capture_key(a, v) > capture_key(b, w),
                        "{a:?}x{v:?} should come before {b:?}x{w:?}"
                    );
                }
            }
        }
    }
    // Among equal victims, the cheaper attacker first.
    for &v in &victims {
        for (i, &a) in attackers.iter().enumerate() {
            for &b in &attackers[..i] {
                assert!(
                    capture_key(b, v) > capture_key(a, v),
                    "{b:?}x{v:?} should come before {a:?}x{v:?}"
                );
            }
        }
    }
}

/// En passant is a pawn taking a pawn; a promotion that captures keeps the capture's order within
/// its class.
#[test]
fn the_noisy_key_reads_the_board() {
    // Kiwipete's eight captures, each named.
    let b = board(&support::standard_fen("kiwipete"));
    for (uci, attacker, victim) in [
        ("e5g6", PieceType::Knight, PieceType::Pawn),
        ("e5d7", PieceType::Knight, PieceType::Pawn),
        ("e5f7", PieceType::Knight, PieceType::Pawn),
        ("e2a6", PieceType::Bishop, PieceType::Bishop),
        ("f3h3", PieceType::Queen, PieceType::Pawn),
        ("f3f6", PieceType::Queen, PieceType::Knight),
        ("g2h3", PieceType::Pawn, PieceType::Pawn),
        ("d5e6", PieceType::Pawn, PieceType::Pawn),
    ] {
        let m = mv(&b, uci);
        assert!(m.is_capture(), "{uci}");
        assert_eq!(noisy_key(&b, m), capture_key(attacker, victim), "{uci}");
    }
    // Promotions with and without capture, and en passant.
    let b = board("r3k3/1P6/8/3pP3/8/8/6K1/8 w - d6 0 1");
    let ep = mv(&b, "e5d6");
    assert!(ep.is_en_passant());
    assert_eq!(
        noisy_key(&b, ep),
        capture_key(PieceType::Pawn, PieceType::Pawn)
    );
    let best_capture = capture_key(PieceType::Pawn, PieceType::Queen);
    let worst_capture = capture_key(PieceType::King, PieceType::Pawn);
    for p in PromoPiece::ALL {
        let push = mv(&b, &format!("b7b8{}", p.to_char()));
        let take = mv(&b, &format!("b7a8{}", p.to_char()));
        assert!(take.is_capture() && push.is_promotion() && take.is_promotion());
        if p == PromoPiece::Queen {
            assert!(noisy_key(&b, push) > best_capture, "{push:?}");
            assert!(noisy_key(&b, take) > noisy_key(&b, push), "{take:?}");
        } else {
            assert!(noisy_key(&b, push) < worst_capture, "{push:?}");
            assert!(noisy_key(&b, take) > noisy_key(&b, push), "{take:?}");
            assert!(noisy_key(&b, take) < worst_capture, "{take:?}");
        }
    }
}

/// In Kiwipete the sorted order is written out, because there the generated order is not it.
#[test]
fn the_noisy_moves_are_sorted_by_key_stably() {
    let mut differs = 0;
    for fen in support::corpus_fens() {
        let b = board(&fen);
        let generated: Vec<Move> = generate_legal(&b).iter().filter(|m| m.is_noisy()).collect();
        let mut list = cadence_core::MoveList::new();
        for &m in &generated {
            list.push(m);
        }
        sort_noisy(&b, &mut list);
        let sorted = list.as_slice().to_vec();
        let mut generated_bits = generated.iter().map(|m| m.to_bits()).collect::<Vec<_>>();
        let mut sorted_bits = sorted.iter().map(|m| m.to_bits()).collect::<Vec<_>>();
        generated_bits.sort_unstable();
        sorted_bits.sort_unstable();
        assert_eq!(generated_bits, sorted_bits, "{fen}: not a permutation");
        for w in sorted.windows(2) {
            let (first, second) = (noisy_key(&b, w[0]), noisy_key(&b, w[1]));
            assert!(
                first >= second,
                "{fen}: {:?} ({first}) before {:?} ({second})",
                w[0],
                w[1]
            );
            if first == second {
                let i = generated.iter().position(|&m| m == w[0]).expect("in list");
                let j = generated.iter().position(|&m| m == w[1]).expect("in list");
                assert!(
                    i < j,
                    "{fen}: tie {:?} {:?} out of generation order",
                    w[0],
                    w[1]
                );
            }
        }
        if sorted != generated {
            differs += 1;
        }
    }
    assert!(differs > 0, "no corpus position is reordered");

    let b = board(&support::standard_fen("kiwipete"));
    let mut list = cadence_core::MoveList::new();
    for m in generate_legal(&b).iter().filter(|m| m.is_noisy()) {
        list.push(m);
    }
    sort_noisy(&b, &mut list);
    let order: Vec<String> = list.iter().map(Move::to_uci_chess960).collect();
    assert_eq!(
        order,
        [
            "e2a6", "f3f6", "g2h3", "d5e6", "e5g6", "e5d7", "e5f7", "f3h3"
        ]
    );
}

// ---------------------------------------------------------------------------
// The order the check evasions are tried in
// ---------------------------------------------------------------------------

/// Taken from the corpus, not constructed, because what the sort is worth depends on how often a
/// horizon check has a noisy answer. A check that is mate generates nothing and is not one of
/// these.
fn for_each_in_check_child(mut f: impl FnMut(&str, Move, &Board, &[Move])) {
    for fen in support::corpus_fens() {
        let mut b = support::position(&fen);
        for m in generate_legal(&b).iter() {
            b.make_move(m);
            if b.in_check() {
                let evasions = generate_legal(&b);
                if !evasions.is_empty() {
                    f(&fen, m, &b, evasions.as_slice());
                }
            }
            b.unmake_move(m);
        }
    }
}

/// `i32::MIN` rather than `picker::QUIET`, so the assertion says below all of them and not the
/// implementation's number.
fn evasion_rank(b: &Board, m: Move) -> i32 {
    if m.is_noisy() {
        noisy_key(b, m)
    } else {
        i32::MIN
    }
}

/// The premise, read off the generator: king moves come first, so capturing the checker is tried
/// after every retreat.
#[test]
fn the_check_evasions_are_generated_king_first() {
    let (mut lists, mut with_noisy, mut king_first, mut noisy_behind_a_king_move) = (0, 0, 0, 0);
    for_each_in_check_child(|fen, m, b, evasions| {
        lists += 1;
        let king = b
            .pieces(b.side_to_move(), PieceType::King)
            .lsb()
            .expect("a side to move has a king");
        assert_eq!(
            evasions[0].from_sq(),
            king,
            "{fen}: after {}, the first evasion is {:?}",
            m.to_uci_chess960(),
            evasions[0]
        );
        king_first += 1;
        let noisy = evasions.iter().position(|e| e.is_noisy());
        if let Some(i) = noisy {
            with_noisy += 1;
            if i > 0 && evasions[..i].iter().any(|e| e.from_sq() == king) {
                noisy_behind_a_king_move += 1;
            }
        }
    });
    println!(
        "{lists} in-check positions, {king_first} led by a king move, \
         {with_noisy} with a noisy evasion, {noisy_behind_a_king_move} of those behind one"
    );
    assert_eq!(king_first, lists);
    assert!(
        noisy_behind_a_king_move > 0,
        "no corpus check answers a retreat before a capture"
    );
}

/// The one place quiescence sorts a list holding quiet moves.
#[test]
fn the_check_evasions_sort_noisy_first_and_keep_generation_order() {
    let mut reordered = 0;
    for_each_in_check_child(|fen, m, b, evasions| {
        let mut list = cadence_core::MoveList::new();
        for &e in evasions {
            list.push(e);
        }
        cadence_engine::picker::sort_evasions(b, &mut list);
        let sorted = list.as_slice().to_vec();
        let mut before = evasions.iter().map(|e| e.to_bits()).collect::<Vec<_>>();
        let mut after = sorted.iter().map(|e| e.to_bits()).collect::<Vec<_>>();
        before.sort_unstable();
        after.sort_unstable();
        assert_eq!(
            before,
            after,
            "{fen}: {} lost an evasion",
            m.to_uci_chess960()
        );
        for w in sorted.windows(2) {
            let (first, second) = (evasion_rank(b, w[0]), evasion_rank(b, w[1]));
            assert!(
                first >= second,
                "{fen}: {:?} ({first}) before {:?} ({second})",
                w[0],
                w[1]
            );
            if first == second {
                let i = evasions.iter().position(|e| *e == w[0]).expect("in list");
                let j = evasions.iter().position(|e| *e == w[1]).expect("in list");
                assert!(
                    i < j,
                    "{fen}: tie {:?} {:?} out of generation order",
                    w[0],
                    w[1]
                );
            }
        }
        if sorted != evasions {
            reordered += 1;
        }
    });
    println!("{reordered} evasion lists come out in a different order");
    assert!(reordered > 0, "no corpus evasion list is reordered");
}

#[test]
fn the_defended_blocker_is_what_it_claims() {
    for (fen, key) in both_colours(DEFENDED_BLOCKER, "h3g1") {
        let mut b = support::position(&fen);
        assert!(b.in_check(), "{fen}: not in check");
        let legal = generate_legal(&b);
        assert_eq!(legal.len(), 1, "{fen}: {:?}", legal.as_slice());
        let key = mv(&b, &key);
        assert_eq!(legal.as_slice()[0], key, "{fen}");
        b.make_move(key);
        assert!(b.in_check(), "{fen}: {key:?} is not check");
        let evasions = generate_legal(&b);
        let noisy: Vec<Move> = evasions.iter().filter(|e| e.is_noisy()).collect();
        assert_eq!(noisy.len(), 1, "{fen}: noisy evasions {noisy:?}");
        assert_eq!(
            evasions.len(),
            8,
            "{fen}: evasions {:?}",
            evasions.as_slice()
        );
        assert!(
            !evasions.as_slice()[0].is_noisy(),
            "{fen}: the capture is generated first"
        );
        let take = noisy[0];
        assert!(
            take.is_capture() && take.to_sq() == key.to_sq(),
            "{fen}: {take:?}"
        );
        assert!(
            loses_material_to_a_recapture(&mut b, take),
            "{fen}: {take:?} is not refuted"
        );
        b.unmake_move(key);
    }
}

/// Quiescence's sort keeps the losing capture of the blocker ahead of the seven king moves, where the
/// main search's sort tries it last.
#[test]
fn the_evasion_sort_keeps_a_losing_capture_ahead_of_the_quiet_evasions() {
    for (fen, key) in both_colours(DEFENDED_BLOCKER, "h3g1") {
        let mut b = support::position(&fen);
        let key = mv(&b, &key);
        b.make_move(key);
        let mut evasions = generate_legal(&b);
        cadence_engine::picker::sort_evasions(&b, &mut evasions);
        assert!(
            evasions.as_slice()[0].is_noisy(),
            "{fen}: the evasion sort moved the losing capture off the head"
        );
        let mut main = generate_legal(&b);
        cadence_engine::picker::sort_from(
            &b,
            &mut main,
            0,
            [Move::NULL; 2],
            &cadence_engine::picker::Tables::none(),
        );
        assert!(
            main.as_slice().last().is_some_and(|m| m.is_noisy()),
            "{fen}: the main search's sort did not try the losing capture last"
        );
        b.unmake_move(key);
    }
}

/// The noisy evasion tried first loses a queen, so a search stopping at the head would score this
/// the other way round. Eleven nodes in either order: a claim about value, not cost.
#[test]
fn a_noisy_evasion_that_loses_is_not_the_answer() {
    for (fen, key) in both_colours(DEFENDED_BLOCKER, "h3g1") {
        let mut b = support::position(&fen);
        let key = mv(&b, &key);
        for depth in 1..=3 {
            let r = search(&mut b, Limits::depth(depth));
            assert_eq!(r.best, key, "{fen}: depth {depth} played {:?}", r.best);
            assert!(
                r.score < points(-300),
                "{fen}: depth {depth} scores {}, so the queen was taken",
                r.score
            );
        }
    }
}

/// Gated on counters, not nodes: lists prepared says the in-check horizon is reached, lists
/// reordered says the sort ran in the search. A node ceiling had stopped separating the builds, and
/// asserting the sorted order directly passes with the sort deleted from `quiesce`.
#[test]
fn ordering_the_check_evasions_reaches_the_head_of_the_list() {
    let (mut lists, mut reordered) = (0u64, 0u64);
    for fen in support::corpus_fens() {
        let mut b = support::position(&fen);
        if generate_legal(&b).is_empty() {
            continue;
        }
        let stop = AtomicBool::new(false);
        let tt = table();
        let mut s = support::search(Limits::depth(2), &stop, &tt);
        s.run(&mut b, &mut Vec::new());
        lists += s.evasion_lists();
        reordered += s.evasion_lists_reordered();
    }
    println!("{lists} evasion lists prepared, {reordered} reordered at the head");
    assert!(
        lists > 0,
        "the corpus at depth two reached no check at the horizon"
    );
    assert!(
        reordered > 0,
        "{lists} evasion lists prepared and the sort moved the head of none"
    );
}
