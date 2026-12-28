// SPDX-License-Identifier: GPL-3.0-or-later

//! `gives_check` answers without making the move, and takes a shorter way for any move that is not
//! a castle, an en passant capture or a promotion. Each test is one way for the shorter way to go
//! wrong, and every answer is also checked against the board once the move is made.

use cadence_core::generate_legal;
use cadence_core::position::Board;

fn checks(fen: &str, uci: &str) -> bool {
    let mut board = Board::from_fen(fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
    let m = generate_legal(&board)
        .iter()
        .find(|m| m.to_uci_chess960() == uci)
        .unwrap_or_else(|| panic!("{uci} is not legal in {fen}"));
    let read = board.gives_check(m);
    board.make_move(m);
    assert_eq!(board.in_check(), read, "{fen}: {uci} read against made");
    read
}

#[test]
fn a_shield_leaving_its_line_discovers_check() {
    assert!(checks("4k3/8/8/8/8/8/4N3/4RK2 w - - 0 1", "e2c3"));
    assert!(checks("4K3/8/8/8/8/8/4n3/4rk2 b - - 0 1", "e2c3"));
    assert!(checks("4k3/8/8/1R6/B7/8/8/6K1 w - - 0 1", "b5b1"));
}

#[test]
fn a_shield_staying_on_its_line_discovers_none() {
    assert!(!checks("4k3/8/8/8/8/8/4P3/4RK2 w - - 0 1", "e2e3"));
    assert!(!checks("4k3/8/8/8/8/8/4P3/4RK2 w - - 0 1", "e2e4"));
}

#[test]
fn a_king_stepping_off_a_line_discovers_check() {
    assert!(checks("4k3/8/8/8/8/8/4K3/4R3 w - - 0 1", "e2d2"));
    assert!(!checks("4k3/8/8/8/8/8/4K3/4R3 w - - 0 1", "e2e3"));
}

#[test]
fn a_piece_checks_from_a_square_its_kind_attacks_the_king_from() {
    assert!(checks("4k3/8/8/3N4/8/8/8/4K3 w - - 0 1", "d5f6"));
    assert!(!checks("4k3/8/8/3N4/8/8/8/4K3 w - - 0 1", "d5e3"));
    assert!(checks("4k3/8/8/8/8/8/4B3/4K3 w - - 0 1", "e2b5"));
    assert!(!checks("4k3/8/8/8/8/8/4B3/4K3 w - - 0 1", "e2d3"));
    assert!(checks("4k3/8/8/8/8/8/8/4K2Q w - - 0 1", "h1h5"));
    assert!(checks("4k3/8/8/8/8/8/8/4K2Q w - - 0 1", "h1h8"));
    assert!(!checks("4k3/8/8/8/8/8/8/4K2Q w - - 0 1", "h1h4"));
}

#[test]
fn a_pawn_checks_towards_its_own_far_rank() {
    assert!(checks("4k3/8/3P4/8/8/8/8/4K3 w - - 0 1", "d6d7"));
    assert!(checks("4k3/8/8/8/8/3p4/8/4K3 b - - 0 1", "d3d2"));
    assert!(!checks("4k3/8/8/3P4/8/8/8/4K3 w - - 0 1", "d5d6"));
}

#[test]
fn a_slider_behind_a_shield_gives_none_and_one_taking_the_shield_does() {
    assert!(!checks("4k3/4p3/8/8/8/8/8/R5K1 w - - 0 1", "a1e1"));
    assert!(checks("4k3/4p3/8/8/8/8/8/R5K1 w - - 0 1", "a1a8"));
    assert!(checks("4k3/8/4p3/8/4R3/8/8/6K1 w - - 0 1", "e4e6"));
    assert!(!checks("4k3/8/4p3/8/4R3/8/8/6K1 w - - 0 1", "e4e5"));
}
