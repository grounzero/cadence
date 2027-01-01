// SPDX-License-Identifier: GPL-3.0-or-later

//! Each position has a node count and an exact list of its moves, because a count can be right by
//! accident when one move is missing and another is extra.

mod support;

macro_rules! edge_perft_tests {
    ($( $name:ident => $selector:literal; )*) => {
        const PERFT_SELECTORS: &[&str] = &[$($selector),*];
        $(
        #[test]
        fn $name() {
            let c = support::edge_case($selector);
            support::assert_perft(concat!("edge [", $selector, "]"), &c.fen, &c.nodes);
        }
        )*
    };
}

edge_perft_tests! {
    perft_king_may_not_retreat_along_the_checking_ray => "retreat ALONG the checking ray";
    perft_en_passant_vertical_pin                     => "VERTICAL pin";
    perft_en_passant_horizontal_double_vacate         => "HORIZONTAL double-vacate";
    perft_en_passant_legal_control                    => "POSITIVE CONTROL: d5xc6";
    perft_en_passant_legal_control_with_bishop        => "POSITIVE CONTROL with a bishop";
    perft_double_check                                => "DOUBLE CHECK";
    perft_underpromotion_interposition                => "UNDERPROMOTION RESOLVING CHECK";
    perft_promotion_giving_check                      => "PROMOTION GIVING CHECK";
    perft_promotion_capture_giving_check              => "PROMOTION-CAPTURE GIVING CHECK";
    perft_en_passant_as_a_check_evasion               => "EN PASSANT AS A CHECK EVASION";
    perft_two_pawns_capturing_the_same_ep_square      => "TWO PAWNS CAPTURING";
}

macro_rules! edge_move_list_tests {
    ($( $name:ident => $selector:literal; )*) => {
        const MOVE_LIST_SELECTORS: &[&str] = &[$($selector),*];
        $(
        #[test]
        fn $name() {
            let c = support::edge_case($selector);
            let expected = support::expected_moves(&c.fen);
            let label = concat!("edge moves [", $selector, "]");

            // The count written beside the list is checked in `corpus_integrity.rs`.
            let mut want = expected.moves.clone();
            want.sort();
            support::assert_move_list(label, &want, &support::legal_uci(label, &c.fen));
        }
        )*
    };
}

edge_move_list_tests! {
    moves_king_may_not_retreat_along_the_checking_ray => "retreat ALONG the checking ray";
    moves_en_passant_vertical_pin                     => "VERTICAL pin";
    moves_en_passant_horizontal_double_vacate         => "HORIZONTAL double-vacate";
    moves_en_passant_legal_control                    => "POSITIVE CONTROL: d5xc6";
    moves_en_passant_legal_control_with_bishop        => "POSITIVE CONTROL with a bishop";
    moves_double_check                                => "DOUBLE CHECK";
    moves_underpromotion_interposition                => "UNDERPROMOTION RESOLVING CHECK";
    moves_promotion_giving_check                      => "PROMOTION GIVING CHECK";
    moves_promotion_capture_giving_check              => "PROMOTION-CAPTURE GIVING CHECK";
    moves_en_passant_as_a_check_evasion               => "EN PASSANT AS A CHECK EVASION";
    moves_two_pawns_capturing_the_same_ep_square      => "TWO PAWNS CAPTURING";
}

/// Black has only a king here, so the move list would be right even if one of the two checking
/// pieces were missed.
#[test]
fn double_check_position_has_exactly_two_checkers() {
    let c = support::edge_case("DOUBLE CHECK");
    let label = "Section 4 checkers [DOUBLE CHECK]";
    let board = cadence_core::Board::from_fen(&c.fen)
        .unwrap_or_else(|e| panic!("{label}: FEN rejected ({e:?})\n  {}", c.fen));
    assert_eq!(
        board.checkers().count(),
        2,
        "{label}: the corpus calls this a double check\n  {}\n  {}",
        c.fen,
        c.reason
    );
}

/// A generator that promoted only to a queen when in check would find four moves here instead of
/// seven.
#[test]
fn underpromotion_evasion_generates_all_four_pieces() {
    let c = support::edge_case("UNDERPROMOTION RESOLVING CHECK");
    let expected = support::expected_moves(&c.fen);
    let label = "Section 4 promotions [UNDERPROMOTION]";

    let want = expected.promotions();
    assert_eq!(
        want.len(),
        4,
        "the corpus list should hold four promotions, got {want:?}"
    );

    let got: Vec<String> = support::legal_uci(label, &c.fen)
        .into_iter()
        .filter(|m| m.len() == 5)
        .collect();
    support::assert_move_list(label, &want, &got);
}

macro_rules! check_claim_tests {
    ($( $name:ident => $selector:literal; )*) => { $(
        /// A promotion that the fixture's note does not name as giving check must not give it.
        #[test]
        fn $name() {
            let c = support::edge_case($selector);
            let expected = support::expected_moves(&c.fen);
            let label = concat!("Section 4 gives_check [", $selector, "]");

            let checking = expected.checking_moves();
            assert!(
                !checking.is_empty(),
                "{label}: the corpus annotation names no checking move, so there is \
                 nothing to assert: the annotation format has changed\n  {}",
                expected.annotation
            );
            let legal = support::legal_uci(label, &c.fen);
            assert!(
                checking.iter().all(|m| legal.contains(m)),
                "{label}: not every move of {checking:?} is legal"
            );

            let board = cadence_core::Board::from_fen(&c.fen)
                .unwrap_or_else(|e| panic!("{label}: FEN rejected ({e:?})\n  {}", c.fen));

            for (uci, mv) in support::legal_moves(label, &c.fen) {
                let is_promotion = uci.len() == 5;
                if !is_promotion && !checking.contains(&uci) {
                    continue;
                }
                let want = checking.contains(&uci);
                assert_eq!(
                    board.gives_check(mv),
                    want,
                    "{label}: `{uci}` {} give check\n  {}\n  {}",
                    if want { "must" } else { "must not" },
                    c.fen,
                    expected.annotation
                );
            }
        }
    )* };
}

check_claim_tests! {
    promotion_check_claims_hold         => "PROMOTION GIVING CHECK";
    promotion_capture_check_claims_hold => "PROMOTION-CAPTURE GIVING CHECK";
}

/// The checking pawn has just moved two squares and the capture lands behind it. That is neither on
/// its square nor between it and the king, the only places where any other answer can land unless
/// the king moves.
#[test]
fn en_passant_capture_is_a_legal_check_evasion() {
    let cases = support::ep_evasions();
    assert_eq!(cases.len(), 1, "expected one ep-evasion row");

    for c in cases {
        let label = format!("ep evasion [{}]", c.mv);
        let board = cadence_core::Board::from_fen(&c.fen)
            .unwrap_or_else(|e| panic!("{label}: FEN rejected ({e:?})\n  {}", c.fen));

        assert_eq!(
            board.checkers().count(),
            1,
            "{label}: this must be a single check\n  {}",
            c.fen
        );

        let moves = support::legal_uci(&label, &c.fen);
        assert!(
            moves.contains(&c.mv),
            "{label}: `{}` must be legal; it is the move a `checker | BETWEEN` \
             target mask cannot reach\n  {}\n  generated: {moves:?}",
            c.mv,
            c.fen
        );

        let dest = c.mv[2..4].to_string();
        assert!(
            !c.mask.contains(&dest),
            "{label}: the corpus mask {:?} contains the destination {dest}, so this \
             position no longer demonstrates anything",
            c.mask
        );
    }
}

/// Two pawns may be able to take on the same en passant square, so a generator that expects at most
/// one such capture would miss a move here.
#[test]
fn both_pawns_may_capture_the_same_ep_square() {
    let c = support::edge_case("TWO PAWNS CAPTURING");
    let label = "two ep captures";
    let expected = support::expected_moves(&c.fen);
    let moves = support::legal_uci(label, &c.fen);

    let ep_square = c
        .fen
        .split_whitespace()
        .nth(3)
        .expect("FEN has an en-passant field");
    let want: Vec<&String> = expected
        .moves
        .iter()
        .filter(|m| m.len() == 4 && &m[2..4] == ep_square)
        .collect();
    assert_eq!(
        want.len(),
        2,
        "the corpus list should hold two captures onto {ep_square}"
    );

    for m in want {
        assert!(
            moves.contains(m),
            "{label}: `{m}` is missing; both pawns capture onto {ep_square}\n  {}\n  \
             generated: {moves:?}",
            c.fen
        );
    }
}

#[test]
fn selectors_partition_the_edge_case_block() {
    let reasons: Vec<String> = support::edge_cases()
        .into_iter()
        .map(|c| c.reason)
        .collect();
    support::assert_selectors_partition("edge cases (perft)", PERFT_SELECTORS, &reasons);
    support::assert_selectors_partition("edge cases (move lists)", MOVE_LIST_SELECTORS, &reasons);
    assert_eq!(
        PERFT_SELECTORS.len(),
        MOVE_LIST_SELECTORS.len(),
        "every edge case needs both a node-count test and a move-list test"
    );
    assert_eq!(PERFT_SELECTORS.len(), reasons.len(), "one selector per row");
}
