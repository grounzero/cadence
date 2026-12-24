// SPDX-License-Identifier: GPL-3.0-or-later

//! Perft from the start arrays seldom reaches the unusual castles of Chess960, so each position
//! here tests one rule. If several fail together, first check that attacks on the king's path are
//! looked for with both the king and the castling rook off the board, as `docs/testing/perft.md`
//! sets out.

mod support;

/// Also keeps the list as `SELECTORS`, so that a test can check that every row of the fixture is
/// used.
macro_rules! castling_tests {
    ($( $white:ident / $black:ident => $selector:literal; )*) => {
        const SELECTORS: &[&str] = &[$($selector),*];

        $(
            #[test]
            fn $white() {
                support::assert_castling_case($selector, support::Stm::White);
            }

            #[test]
            fn $black() {
                support::assert_castling_case($selector, support::Stm::Black);
            }
        )*
    };
}

castling_tests! {
    white_kingside_king_does_not_move / black_kingside_king_does_not_move
        => "g1->g1";
    white_kingside_rook_does_not_move / black_kingside_rook_does_not_move
        => "ROOK DOES NOT MOVE";
    white_kingside_pure_swap / black_kingside_pure_swap
        => "PURE SWAP";
    white_queenside_king_does_not_move / black_queenside_king_does_not_move
        => "c1->c1";
    white_queenside_rook_lands_on_king_origin / black_queenside_rook_lands_on_king_origin
        => "LANDS ON THE KING'S ORIGIN";
    white_side_is_derived_from_rook_file / black_side_is_derived_from_rook_file
        => "Rook is KINGSIDE";

    white_rook_path_must_be_empty / black_rook_path_must_be_empty
        => "knight BLOCKS the rook path";
    white_rook_path_may_be_attacked / black_rook_path_may_be_attacked
        => "rook path must be EMPTY, not unattacked";
    white_square_off_the_king_path_may_be_attacked / black_square_off_the_king_path_may_be_attacked
        => "attacked and irrelevant";

    white_back_rank_pinned_rook_is_illegal / black_back_rank_pinned_rook_is_illegal
        => "BACK-RANK PINNED ROOK";
    white_rook_vacating_exposes_the_king_path / black_rook_vacating_exposes_the_king_path
        => "rook VACATING e1";
    white_rook_destination_attacked_once_lifted / black_rook_destination_attacked_once_lifted
        => "the rook's destination IS f1";

    white_castling_out_of_check_is_illegal / black_castling_out_of_check_is_illegal
        => "OUT OF check";
    white_king_path_crossing_attack_is_illegal / black_king_path_crossing_attack_is_illegal
        => "king's path b1->g1";

    white_ambiguity_proof_position / black_ambiguity_proof_position
        => "THE AMBIGUITY PROOF";
}

/// From f1 the king can castle to g1 or simply step there, so naming a castle by the king's new
/// square would name two moves. Naming it by the rook's square is always clear, because no other
/// move lands on a rook of the same side.
#[test]
fn king_destination_notation_is_ambiguous() {
    let proofs = support::ambiguity_proofs();
    assert_eq!(
        proofs.len(),
        2,
        "the proof should be stated for both colours"
    );

    for (fen, expected) in proofs {
        let label = format!("ambiguity proof [{fen}]");
        let got = support::legal_uci(&label, &fen);

        let mut sorted = expected.clone();
        sorted.sort();
        support::assert_move_list(&label, &sorted, &got);

        let rank = if fen.contains(" w ") { '1' } else { '8' };
        let quiet = format!("f{rank}g{rank}");
        let castle = format!("f{rank}h{rank}");
        for m in [&quiet, &castle] {
            assert!(
                got.iter().any(|g| g == m),
                "{label}: `{m}` must be legal; the whole point is that both are\n  {fen}"
            );
        }
    }
}

#[test]
fn selectors_partition_the_castling_block() {
    let reasons: Vec<String> = support::castling_cases()
        .into_iter()
        .map(|c| c.reason)
        .collect();
    support::assert_selectors_partition("castling block", SELECTORS, &reasons);
    assert_eq!(
        SELECTORS.len() * 2,
        reasons.len(),
        "every rule should have exactly two rows, one per colour"
    );
}
