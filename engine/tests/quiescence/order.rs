// SPDX-License-Identifier: GPL-3.0-or-later

//! The order in which the quiescence search tries captures, promotions and replies to a check.

use std::sync::atomic::AtomicBool;

use cadence_core::position::Board;
use cadence_core::types::PromoPiece;
use cadence_core::{Move, PieceType, generate_legal};
use cadence_engine::picker::{capture_key, noisy_key, sort_noisy};
use cadence_engine::search::Limits;

use super::{DEFENDED_BLOCKER, both_colours, loses_material_to_a_recapture, mv};
use crate::support::{self, board, searched as search, table};
use cadence_engine::score::points;

/// The king is only ever an attacker. This order decides which moves the quiescence search looks at
/// first, so changing it changes the bench count.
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

/// En passant counts as a pawn taking a pawn. A promotion that also captures comes before the same
/// promotion without a capture.
#[test]
fn the_noisy_key_reads_the_board() {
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

/// Kiwipete's order is also written out in full, because there the sort has to change the order the
/// moves were generated in.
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

/// The corpus is used and not positions made for this test, because what the sort is worth depends
/// on how often a check just past the horizon can be answered by a capture. A check that is mate
/// has no replies and is left out.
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

/// `i32::MIN` puts the quiet moves below every noisy one without repeating the picker's own number
/// for them.
fn evasion_rank(b: &Board, m: Move) -> i32 {
    if m.is_noisy() {
        noisy_key(b, m)
    } else {
        i32::MIN
    }
}

/// The generator puts the king's moves first, so without a sort a capture of the checking piece by
/// another piece would be tried after every retreat. This checks that it still does, because that
/// is the main reason for the sort.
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

/// Only in check does the quiescence search sort a list that holds quiet moves too.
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

/// The main search tries this losing capture last. The quiescence search has no history to rank the
/// quiet replies by, so its sort leaves the capture ahead of them.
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

/// One of Black's replies, taking the knight, loses the queen, so a search that settled for it
/// would take White to be winning. This is a test of the score and not of the number of nodes.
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

/// A test of the sorted order alone would pass even if `quiesce` never sorted. So this counts the
/// lists a real search prepared, and those whose first move the sort changed.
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
