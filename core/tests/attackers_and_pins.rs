// SPDX-License-Identifier: GPL-3.0-or-later

//! A mistake in attacks or in pins shows in perft only as a count that is slightly wrong, so both
//! are compared here with the slow, simple versions in `support::naive`. Random positions are
//! included because start arrays have no pins.

mod support;

use cadence_core::bitboard::Bitboard;
use cadence_core::position::Board;
use cadence_core::types::{Colour, PieceType, Square};
use support::generative as generate;
use support::naive;

const RANDOM_PLACEMENTS: usize = 2_000;
const WALKS: usize = 60;
const PLIES_PER_WALK: usize = 30;

fn corpus_fens() -> Vec<String> {
    let mut fens: Vec<String> = support::standard_positions()
        .into_iter()
        .map(|p| p.fen)
        .collect();
    fens.extend(support::dfrc_arrays().into_iter().map(|a| a.fen));
    fens.extend(support::castling_cases().into_iter().map(|c| c.fen));
    fens.extend(support::edge_cases().into_iter().map(|c| c.fen));
    fens.extend(support::rights_captures().into_iter().map(|r| r.fen));
    fens.extend(support::immediate_castles().into_iter().map(|r| r.fen));
    fens.push(support::move_capacity().fen);
    fens
}

fn random_fens() -> Vec<String> {
    let mut rng = generate::Rng::new(0x0A77_ACC5_0000_0001);
    (0..RANDOM_PLACEMENTS)
        .map(|_| naive::random_placement_fen(&mut rng))
        .collect()
}

/// Callers of `attackers_to` pass their own occupancy, often with a piece lifted off the board, so
/// several are tried here.
fn occupancies(board: &Board, rng: &mut generate::Rng) -> Vec<(String, Bitboard)> {
    let occ = board.occupied();
    let mut out = vec![
        ("board".to_string(), occ),
        (
            "white king lifted".to_string(),
            occ.without(board.king_square(Colour::White)),
        ),
        (
            "black king lifted".to_string(),
            occ.without(board.king_square(Colour::Black)),
        ),
        ("empty".to_string(), Bitboard::EMPTY),
    ];
    for i in 0..3 {
        out.push((
            format!("random subset {i}"),
            Bitboard(occ.0 & rng.next_u64()),
        ));
    }
    out
}

fn assert_attackers(label: &str, board: &Board, rng: &mut generate::Rng) {
    for (name, occ) in occupancies(board, rng) {
        for sq in Square::all() {
            let got = board.attackers_to(sq, occ);
            let want = naive::attackers_to(board, sq, occ);
            assert_eq!(
                got,
                want,
                "{label}: attackers_to({sq}) under {name}\n  {}\ngot\n{got:?}\nwant\n{want:?}",
                board.to_fen(cadence_core::FenStyle::Shredder)
            );
        }
    }
    let us = board.side_to_move();
    let want = naive::attackers_to(board, board.king_square(us), board.occupied())
        & board.by_colour(us.flip());
    assert_eq!(board.checkers(), want, "{label}: checkers");
    assert_eq!(board.in_check(), want.any(), "{label}: in_check");
}

fn assert_pins(label: &str, board: &Board) {
    for c in Colour::ALL {
        let (blockers, pinners) = naive::blockers_and_pinners(board, c);
        assert_eq!(
            board.blockers(c),
            blockers,
            "{label}: blockers({c:?})\n  {}\ngot\n{:?}\nwant\n{blockers:?}",
            board.to_fen(cadence_core::FenStyle::Shredder),
            board.blockers(c)
        );
        assert_eq!(
            board.pinners(c),
            pinners,
            "{label}: pinners({c:?})\n  {}\ngot\n{:?}\nwant\n{pinners:?}",
            board.to_fen(cadence_core::FenStyle::Shredder),
            board.pinners(c)
        );
        let them = c.flip();
        let sliders = board.pieces(them, PieceType::Bishop)
            | board.pieces(them, PieceType::Rook)
            | board.pieces(them, PieceType::Queen);
        assert_eq!(
            pinners & !sliders,
            Bitboard::EMPTY,
            "{label}: pinners are enemy sliders"
        );
        assert!(
            !blockers.contains(board.king_square(c)),
            "{label}: the king is not a blocker"
        );
    }
}

#[test]
fn attackers_to_matches_brute_force_over_the_corpus() {
    let mut rng = generate::Rng::new(1);
    for fen in corpus_fens() {
        let board = Board::from_fen(&fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
        assert_attackers(&fen, &board, &mut rng);
    }
}

#[test]
fn attackers_to_matches_brute_force_over_random_placements() {
    let mut rng = generate::Rng::new(2);
    for fen in random_fens() {
        let board = Board::from_fen(&fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
        assert_attackers(&fen, &board, &mut rng);
    }
}

#[test]
fn blockers_and_pinners_match_the_definition_over_the_corpus() {
    for fen in corpus_fens() {
        let board = Board::from_fen(&fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
        assert_pins(&fen, &board);
    }
}

#[test]
fn blockers_and_pinners_match_the_definition_over_random_placements() {
    let mut pinned_seen = 0usize;
    let mut enemy_blocker_seen = 0usize;
    for fen in random_fens() {
        let board = Board::from_fen(&fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
        assert_pins(&fen, &board);
        for c in Colour::ALL {
            pinned_seen += (board.blockers(c) & board.by_colour(c)).count() as usize;
            enemy_blocker_seen += (board.blockers(c) & board.by_colour(c.flip())).count() as usize;
        }
    }
    // With too few pins, the comparisons above would mostly be between empty sets.
    assert!(
        pinned_seen > 200,
        "only {pinned_seen} pinned pieces seen; the generator is too tame"
    );
    assert!(
        enemy_blocker_seen > 200,
        "only {enemy_blocker_seen} enemy blockers seen"
    );
}

/// Random games, so that boards left by `make_move` are checked and not only boards read from a
/// FEN.
#[test]
fn both_halves_hold_along_walks() {
    let seeds = generate::walk_seeds();
    let mut rng = generate::Rng::new(3);
    let mut nodes = 0usize;
    for walk in 0..WALKS {
        let fen = &seeds[walk % seeds.len()];
        let mut board = Board::from_fen(fen).unwrap_or_else(|e| panic!("{fen}: {e:?}"));
        for ply in 0..PLIES_PER_WALK {
            let label = format!("walk {walk} ply {ply} from {fen}");
            assert_attackers(&label, &board, &mut rng);
            assert_pins(&label, &board);
            nodes += 1;
            let legal = naive::legal(&board);
            if legal.is_empty() {
                break;
            }
            board.make_move(legal[rng.below(legal.len())]);
        }
    }
    assert!(nodes > WALKS * 10, "walks ended early: {nodes} nodes");
}

/// Known positions with their answers written out, so a failure is easy to read.
#[test]
fn pins_by_hand() {
    // The bishop on b5 pins the knight on d3 to the king on f1.
    let b = Board::from_fen("4k3/8/8/1b6/8/3N4/8/5K2 w - - 0 1").expect("fen");
    assert_eq!(b.blockers(Colour::White), Square::D3.bb());
    assert_eq!(b.pinners(Colour::White), Square::B5.bb());
    assert_eq!(b.blockers(Colour::Black), Bitboard::EMPTY);

    // With two pieces between the rook and the king, neither is a blocker.
    let b = Board::from_fen("4k3/8/8/8/8/8/8/r1NBK3 w - - 0 1").expect("fen");
    assert_eq!(b.blockers(Colour::White), Bitboard::EMPTY);
    assert_eq!(b.pinners(Colour::White), Bitboard::EMPTY);

    // A piece on the rook's own side counts as a blocker too, because moving it away would give
    // check.
    let b = Board::from_fen("4k3/8/8/8/8/8/8/r1n1K3 w - - 0 1").expect("fen");
    assert_eq!(b.blockers(Colour::White), Square::C1.bb());
    assert_eq!(b.pinners(Colour::White), Square::A1.bb());

    // Neither pawn is a blocker, because taking one away leaves the other in the rook's path. An en
    // passant capture takes both away at once, so blockers alone cannot show that it is illegal.
    let b = Board::from_fen("8/8/8/K2pP2r/8/8/8/7k w - d6 0 1").expect("fen");
    assert_eq!(b.blockers(Colour::White), Bitboard::EMPTY);
    assert!(!b.in_check());

    // The rook already gives check, so it is a checker and not a pinner. The bishop pins the pawn.
    let b = Board::from_fen("4k3/8/8/8/1b6/8/3P4/r3K3 w - - 0 1").expect("fen");
    assert_eq!(b.checkers(), Square::A1.bb());
    assert!(b.in_check());
    assert_eq!(b.blockers(Colour::White), Square::D2.bb());
    assert_eq!(b.pinners(Colour::White), Square::B4.bb());
    let b = Board::from_fen("4k3/8/8/8/1b6/8/3P4/4K3 w - - 0 1").expect("fen");
    assert!(!b.in_check());
    assert_eq!(b.blockers(Colour::White), Square::D2.bb());
    assert_eq!(b.pinners(Colour::White), Square::B4.bb());
    // The queen on b2 shares no line with the king on e1, so it pins nothing.
    let b = Board::from_fen("4k3/8/8/8/8/8/1q1P4/4K3 w - - 0 1").expect("fen");
    assert_eq!(b.blockers(Colour::White), Bitboard::EMPTY);
    assert_eq!(b.pinners(Colour::White), Bitboard::EMPTY);
}

/// The direction in which a pawn attacks is easy to get backwards, so the answers are written out.
#[test]
fn attackers_by_hand() {
    let b = Board::from_fen("4k3/8/8/3p4/4P3/8/8/4K3 w - - 0 1").expect("fen");
    let occ = b.occupied();
    // Each pawn attacks the two squares diagonally ahead of it and not the one straight ahead.
    assert_eq!(b.attackers_to(Square::E4, occ), Square::D5.bb());
    assert_eq!(b.attackers_to(Square::D5, occ), Square::E4.bb());
    assert_eq!(b.attackers_to(Square::E5, occ), Bitboard::EMPTY);
    assert_eq!(b.attackers_to(Square::D4, occ), Bitboard::EMPTY);
    assert_eq!(b.attackers_to(Square::C4, occ), Square::D5.bb());
    assert_eq!(b.attackers_to(Square::F5, occ), Square::E4.bb());
    // Attackers of both colours are returned, whichever side is to move.
    assert_eq!(b.attackers_to(Square::D1, occ), Square::E1.bb());
    assert_eq!(b.attackers_to(Square::D8, occ), Square::E8.bb());

    // With the knight on d1 lifted out of `occ`, the rook on a1 attacks e1.
    let b = Board::from_fen("4k3/8/8/8/8/8/8/R2nK3 w - - 0 1").expect("fen");
    let occ = b.occupied();
    assert_eq!(b.attackers_to(Square::E1, occ), Bitboard::EMPTY);
    assert_eq!(
        b.attackers_to(Square::E1, occ.without(Square::D1)),
        Square::A1.bb()
    );
    assert_eq!(
        b.attackers_to(Square::D1, occ),
        Square::A1.bb() | Square::E1.bb()
    );
}
