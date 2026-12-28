// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests a position with 218 legal moves, the most known in any legal position. `MoveList::push`
//! ignores a move that does not fit, so a list too short for them would lose moves without an
//! error.

mod support;

#[test]
fn perft_at_maximum_move_count() {
    let c = support::move_capacity();
    support::assert_perft("capacity", &c.fen, &c.nodes);
}

/// Compares the moves themselves, because any 218 moves would have the right count.
#[test]
fn move_list_at_maximum_capacity() {
    let c = support::move_capacity();
    let expected = support::expected_moves(&c.fen);
    let label = "capacity moves";

    let mut want = expected.moves.clone();
    want.sort();
    assert_eq!(want.len(), 218, "the corpus list should hold 218 moves");

    support::assert_move_list(label, &want, &support::legal_uci(label, &c.fen));
}
