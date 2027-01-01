// SPDX-License-Identifier: GPL-3.0-or-later

//! Other tests check at most the sign of an exchange, so each value is compared with a second
//! implementation that plays the exchange out through the legal move generator. Both take with the
//! least valuable piece first: by value, then `PieceType` order, then square, with the king at zero
//! so that it goes first.

mod support;

use cadence_core::fen::FenStyle;
use cadence_core::position::Board;
use cadence_core::types::{File, Rank};
use cadence_core::{
    Bitboard, Colour, Move, Piece, PieceType, START_FEN, Square, generate_legal, parse_uci,
};
use cadence_engine::static_exchange::{VALUES, see, see_ge, value};
use support::{Rng, board, mirror_fen, mirror_uci};

fn fen(b: &Board) -> String {
    b.to_fen(FenStyle::Shredder)
}

fn mv(b: &Board, uci: &str) -> Move {
    let legal = generate_legal(b);
    parse_uci(&legal, uci).unwrap_or_else(|| panic!("{uci} is not legal in {}", fen(b)))
}

fn sq(s: &str) -> Square {
    Square::from_algebraic(s).unwrap_or_else(|| panic!("not a square: {s}"))
}

fn piece_type_at(b: &Board, s: Square) -> PieceType {
    b.piece_at(s).map_or_else(
        || panic!("no piece on {s} in {}", fen(b)),
        Piece::piece_type,
    )
}

/// How often each case came up, counted by `oracle` below, which does not use the function under
/// test.
#[derive(Debug, Default)]
struct Census {
    positions: usize,
    in_check_at_root: usize,
    moves: usize,
    captures: usize,
    castles: usize,
    en_passant: usize,
    promotes_first: usize,
    promotes_later: usize,
    /// Pieces that attack the square only once another has left the line in front of them.
    x_rays: usize,
    /// Pieces that attack the square and may not take on it, while no piece elsewhere gives check.
    pinned: usize,
    /// The same, while a piece elsewhere gives check.
    barred_by_check: usize,
    /// Kings that attack the square and may not go there.
    king_refused: usize,
    king_recaptures: usize,
    declined: usize,
    /// In captures, the first included.
    longest: usize,
}

fn gained(b: &Board, m: Move) -> i32 {
    let victim = if m.is_en_passant() {
        value(PieceType::Pawn)
    } else if m.is_capture() {
        value(piece_type_at(b, m.to_sq()))
    } else {
        0
    };
    let bonus = m
        .promotion_piece()
        .map_or(0, |p| value(p.piece_type()) - value(PieceType::Pawn));
    victim + bonus
}

/// With `best`, every legal recapture is tried, where `see` takes only with the cheapest piece.
fn play_out(
    b: &mut Board,
    to: Square,
    root_attackers: Bitboard,
    best: bool,
    depth: usize,
    census: &mut Census,
) -> i32 {
    let stm = b.side_to_move();
    let legal = generate_legal(b);
    let candidates: Vec<Move> = legal
        .iter()
        .filter(|m| m.to_sq() == to && m.is_capture() && !m.is_en_passant())
        .collect();

    let pseudo = b.attackers_to(to, b.occupied()) & b.by_colour(stm);
    let checked_from_elsewhere = (b.checkers() & !to.bb()).any();
    for s in pseudo {
        if candidates.iter().any(|m| m.from_sq() == s) {
            continue;
        }
        if piece_type_at(b, s) == PieceType::King {
            census.king_refused += 1;
        } else if checked_from_elsewhere {
            census.barred_by_check += 1;
        } else {
            census.pinned += 1;
        }
    }
    if candidates.is_empty() {
        census.longest = census.longest.max(depth);
        return 0;
    }

    // A promoting pawn is four moves with the same key, and the best of them is taken.
    let key = |m: &Move| {
        let pt = piece_type_at(b, m.from_sq());
        (value(pt), pt.index(), m.from_sq().index())
    };
    let cheapest = candidates.iter().map(key).min().expect("a candidate");
    let tried: Vec<Move> = candidates
        .into_iter()
        .filter(|m| best || key(m) == cheapest)
        .collect();

    let mut result = i32::MIN;
    for m in tried {
        if !best {
            if !root_attackers.contains(m.from_sq()) {
                census.x_rays += 1;
            }
            if piece_type_at(b, m.from_sq()) == PieceType::King {
                census.king_recaptures += 1;
            }
            if m.is_promotion() {
                census.promotes_later += 1;
            }
        }
        let g = gained(b, m);
        b.make_move(m);
        let reply = play_out(b, to, root_attackers, best, depth + 1, census);
        b.unmake_move(m);
        result = result.max(g - reply);
    }
    if !best && result < 0 {
        census.declined += 1;
    }
    result.max(0)
}

fn oracle(b: &mut Board, m: Move, best: bool, census: &mut Census) -> i32 {
    if !best {
        census.moves += 1;
        if m.is_capture() {
            census.captures += 1;
        }
        if m.is_en_passant() {
            census.en_passant += 1;
        }
        if m.is_promotion() {
            census.promotes_first += 1;
        }
    }
    if m.is_castle() {
        if !best {
            census.castles += 1;
        }
        return 0;
    }
    let to = m.to_sq();
    let root_attackers = b.attackers_to(to, b.occupied());
    let g = gained(b, m);
    b.make_move(m);
    let reply = play_out(b, to, root_attackers, best, 1, census);
    b.unmake_move(m);
    g - reply
}

/// The two messages differ because the failures do: either the position is not what its author
/// thought, or the function is wrong.
fn check(b: &Board, uci: &str, expected: i32) {
    let m = mv(b, uci);
    let mut census = Census::default();
    let played = oracle(&mut b.duplicate(), m, false, &mut census);
    assert_eq!(
        played,
        expected,
        "{} {uci}: the play-out says {played}, the hand says {expected}; the position does not claim what it thinks",
        fen(b)
    );
    let got = see(b, m);
    assert_eq!(
        got,
        expected,
        "{} {uci}: see says {got}, the play-out and the hand say {expected}",
        fen(b)
    );
    assert!(
        see_ge(b, m, expected) && !see_ge(b, m, expected + 1),
        "{} {uci}: see_ge does not place the exchange at {expected}",
        fen(b)
    );
}

fn check_both(fen_w: &str, uci: &str, expected: i32) {
    check(&board(fen_w), uci, expected);
    check(&board(&mirror_fen(fen_w)), &mirror_uci(uci), expected);
}

const WORKED_BY_HAND: &str = "\
3rk3/8/8/3p4/8/3R4/8/3RK3 w - - 0 1      | d3d5  | 100  | a second rook behind the first
3rk3/8/8/3p4/8/3R4/8/4K3 w - - 0 1       | d3d5  | -400 | and without it
4k3/8/2n5/8/B2p4/5N2/8/6K1 w - - 0 1     | f3d4  | 100  | the knight that defends is pinned
4k3/3p4/2n5/8/B2p4/5N2/8/6K1 w - - 0 1   | f3d4  | -200 | and is free with a pawn on the line
7k/8/8/4b3/8/8/1B6/K2Q4 w - - 0 1        | d1d4  | -600 | a pinned bishop takes along its pin
k6r/5nP1/8/8/8/8/8/K6R w - - 0 1         | h1h8  | 500  | taking back lets the pawn promote
k6r/5nP1/8/8/8/8/8/K6R w - - 0 1         | g7h8q | 700  | the pawn takes first and promotes
3r3k/8/8/3pP3/8/8/8/3R3K w - d6 0 1      | e5d6  | 100  | en passant opens the rook's file
3r3k/8/8/3pP3/8/8/8/7K w - d6 0 1        | e5d6  | 0    | and with no rook
6k1/2p5/8/3pP3/8/8/B7/4K3 w - d6 0 1     | e5d6  | 100  | and the bishop's line
6k1/2p5/8/3pP3/8/8/8/4K3 w - d6 0 1      | e5d6  | 0    | and with no bishop
4k3/3n4/2P5/8/B7/8/8/7K w - - 0 1        | c6d7  | 300  | the pawn opens the bishop's line
4k3/3n4/2P5/8/8/8/8/7K w - - 0 1         | c6d7  | 200  | and with no bishop the king takes
4k3/2p5/3p4/8/4N3/8/8/4R2K w - - 0 1     | e4d6  | 100  | the rook's check stops the pawn
4k3/2p5/3p4/8/4N3/8/8/7K w - - 0 1       | e4d6  | -200 | and with no rook
4k3/4b3/4n3/2p5/1P6/1N6/8/4R2K w - - 0 1 | b3c5  | 100  | the knight's leaving pins the bishop
3q3k/8/8/3n4/4P3/8/8/3R3K w - - 0 1      | d1d5  | 300  | the queen leaves a guarded rook
3q3k/8/8/3n4/8/8/8/3R3K w - - 0 1        | d1d5  | -200 | and takes one with no guard
3q3k/8/8/3n4/4P3/8/8/3R3K w - - 0 1      | e4d5  | 300  | and leaves a guarded pawn
3q3k/8/8/8/4P3/8/8/3R3K w - - 0 1        | d1d5  | 0    | a quiet move to a guarded square
3q3k/8/8/8/8/8/8/3R3K w - - 0 1          | d1d5  | -500 | and to one with no guard
3q3k/8/8/8/8/8/8/3R3K w - - 0 1          | h1h2  | 0    | nothing takes a king
4k3/8/8/3b4/8/8/8/3RK3 w - - 0 1         | d1d5  | 300  | a bishop for nothing";

#[test]
fn exchanges_worked_by_hand_are_worth_what_the_hand_says() {
    for line in WORKED_BY_HAND.lines() {
        let row: Vec<&str> = line.split('|').map(str::trim).collect();
        println!("{}", row[3]);
        check_both(row[0], row[1], row[2].parse().expect("a value"));
    }
}

#[test]
fn the_values_order_the_pieces_and_make_a_minor_for_a_minor_level() {
    use PieceType::{Bishop, King, Knight, Pawn, Queen, Rook};
    assert!(value(Pawn) < value(Knight));
    assert_eq!(value(Knight), value(Bishop), "a minor for a minor is level");
    assert!(value(Bishop) < value(Rook));
    assert!(value(Rook) < value(Queen));
    assert_eq!(
        value(King),
        0,
        "the first to recapture, never read into a result"
    );
    for pt in PieceType::ALL {
        assert_eq!(value(pt), VALUES[pt.index()]);
    }
    // The usual relations between the pieces, so that the sign of an exchange is what a player
    // would say.
    assert!(2 * value(Knight) > value(Rook));
    assert_eq!(value(Rook) + value(Pawn), 2 * value(Knight));
    assert!(value(Queen) > value(Rook) + value(Bishop));
}

/// The rook on d1 attacks d5 only once the rook in front of it has left (an x-ray), and counting it
/// turns a loss into a gain.
#[test]
fn an_x_ray_behind_the_capturer_is_counted() {
    let with = "3rk3/8/8/3p4/8/3R4/8/3RK3 w - - 0 1";
    let without = "3rk3/8/8/3p4/8/3R4/8/4K3 w - - 0 1";
    let b = board(with);
    let (d1, d3, d5) = (sq("d1"), sq("d3"), sq("d5"));
    assert!(
        !b.attackers_to(d5, b.occupied()).contains(d1),
        "the rook on d1 must not attack d5 while d3 is occupied"
    );
    assert!(
        b.attackers_to(d5, b.occupied().without(d3)).contains(d1),
        "and must once d3 is lifted"
    );
    // Rxd5, Rxd5 and Rxd5 gain 100, 500 and 500, so the second white rook wins the pawn.
    check_both(with, "d3d5", 100);
    // Without it, Rxd5 Rxd5 gives a rook for a pawn.
    check_both(without, "d3d5", -400);
}

#[test]
fn a_pinned_defender_does_not_recapture_and_a_blocker_on_the_pin_line_frees_it() {
    let pinned = "4k3/8/2n5/8/B2p4/5N2/8/6K1 w - - 0 1";
    let freed = "4k3/3p4/2n5/8/B2p4/5N2/8/6K1 w - - 0 1";
    let c6 = sq("c6");
    assert!(
        board(pinned).blockers(Colour::Black).contains(c6),
        "the knight on c6 must be pinned"
    );
    assert!(
        !board(freed).blockers(Colour::Black).contains(c6),
        "and not once d7 is occupied"
    );
    check_both(pinned, "f3d4", 100);
    check_both(freed, "f3d4", -200);
}

/// A pinned piece may still move along its pin, so a rule that refused every pinned piece would
/// call this queen move safe. The first move is quiet because the squares along a pin are empty.
#[test]
fn a_pinned_piece_captures_along_its_pin_line() {
    let fen_w = "7k/8/8/4b3/8/8/1B6/K2Q4 w - - 0 1";
    let b = board(fen_w);
    let (d4, e5, h8) = (sq("d4"), sq("e5"), sq("h8"));
    assert!(
        b.blockers(Colour::Black).contains(e5),
        "the bishop on e5 must be pinned"
    );
    assert!(
        cadence_core::attacks::aligned(h8, e5, d4),
        "and d4 must lie on its pin line"
    );
    assert!(b.piece_at(d4).is_none(), "and d4 must be empty");
    // Qd4 takes nothing, then Bxd4 gains 900 and Bxd4 300.
    check_both(fen_w, "d1d4", -600);
}

#[test]
fn a_promotion_on_a_recapture_is_worth_the_promoted_piece() {
    let fen_w = "k6r/5nP1/8/8/8/8/8/K6R w - - 0 1";
    let b = board(fen_w);
    let h8 = sq("h8");
    assert_eq!(h8.rank(), Rank::Eight);
    assert!(
        b.attackers_to(h8, b.occupied()).contains(sq("g7")),
        "the pawn on g7 must attack h8"
    );
    // The knight declines: Nxh8 takes 500, but gxh8=Q then gains 300 and another 800 for the
    // promotion. With no promotion it would take, and the exchange would be worth 300.
    check_both(fen_w, "h1h8", 500);
    // When the pawn takes first, gxh8=Q gains 1,300, then Nxh8 900 and Rxh8 300.
    check_both(fen_w, "g7h8q", 700);
}

/// An en passant capture empties the captured pawn's square as well as the capturer's, and that
/// lets the rook on d1 attack d6.
#[test]
fn en_passant_opens_the_file_behind_the_captured_pawn() {
    let with = "3r3k/8/8/3pP3/8/8/8/3R3K w - d6 0 1";
    let without = "3r3k/8/8/3pP3/8/8/8/7K w - d6 0 1";
    let b = board(with);
    let (d1, d5, d6) = (sq("d1"), sq("d5"), sq("d6"));
    assert_eq!(b.ep_square(), Some(d6));
    assert!(
        !b.attackers_to(d6, b.occupied()).contains(d1),
        "the rook on d1 must not attack d6 while the black pawn stands on d5"
    );
    assert!(
        b.attackers_to(d6, b.occupied().without(d5)).contains(d1),
        "and must once the captured pawn is lifted"
    );
    let m = mv(&b, "e5d6");
    assert!(m.is_en_passant());
    // exd6, Rxd6 and Rxd6 gain 100, 100 and 500, so Black does not take back.
    check_both(with, "e5d6", 100);
    // Without the rook behind, exd6 Rxd6 is a pawn each.
    check_both(without, "e5d6", 0);
}

/// By leaving c6 the pawn opens the bishop's diagonal onto the square it takes on. Attackers read
/// before the move would miss the bishop and let the king take.
#[test]
fn a_king_does_not_recapture_onto_a_square_the_capturer_uncovered() {
    let with = "4k3/3n4/2P5/8/B7/8/8/7K w - - 0 1";
    let without = "4k3/3n4/2P5/8/8/8/8/7K w - - 0 1";
    let b = board(with);
    let (a4, c6, d7) = (sq("a4"), sq("c6"), sq("d7"));
    assert!(
        !b.attackers_to(d7, b.occupied()).contains(a4),
        "the bishop must not attack d7 while the pawn stands on c6"
    );
    assert!(
        b.attackers_to(d7, b.occupied().without(c6)).contains(a4),
        "and must once the pawn has left"
    );
    check_both(with, "c6d7", 300);
    check_both(without, "c6d7", 200);
}

/// By leaving the e-file the knight uncovers a check from the rook, and the pawn that defends d6
/// cannot answer that check by taking.
#[test]
fn a_discovered_check_bars_every_recapture_but_the_kings() {
    let with = "4k3/2p5/3p4/8/4N3/8/8/4R2K w - - 0 1";
    let without = "4k3/2p5/3p4/8/4N3/8/8/7K w - - 0 1";
    let mut b = board(with);
    let m = mv(&b, "e4d6");
    b.make_move(m);
    assert!(
        b.checkers().contains(sq("e1")),
        "the rook on e1 must be giving check once the knight has left e4"
    );
    assert!(
        generate_legal(&b).iter().all(|r| r.to_sq() != sq("d6")),
        "and no recapture on d6 may be legal"
    );
    b.unmake_move(m);
    check_both(with, "e4d6", 100);
    check_both(without, "e4d6", -200);
}

/// Neither black piece on the e-file is pinned at first; the knight's recapture leaves the bishop
/// behind it pinned. Pins worked out once at the start would let the bishop take.
#[test]
fn a_pin_that_arises_during_the_exchange_is_seen() {
    let fen_w = "4k3/4b3/4n3/2p5/1P6/1N6/8/4R2K w - - 0 1";
    let mut b = board(fen_w);
    let e7 = sq("e7");
    assert!(
        !b.blockers(Colour::Black).contains(e7),
        "the bishop on e7 must not be pinned at the root"
    );
    let first = mv(&b, "b3c5");
    b.make_move(first);
    let second = mv(&b, "e6c5");
    b.make_move(second);
    assert!(
        b.blockers(Colour::Black).contains(e7),
        "and must be once the knight has left e6"
    );
    b.unmake_move(second);
    b.unmake_move(first);
    // Nxc5, Nxc5 and bxc5 gain 100, 300 and 300, and the bishop may not take back. If it could, the
    // exchange would be worth 0.
    check_both(fen_w, "b3c5", 100);
}

/// The queen could take back, but the pawn would then take the queen, so Black does better to stop.
#[test]
fn the_side_to_move_may_decline() {
    let with = "3q3k/8/8/3n4/4P3/8/8/3R3K w - - 0 1";
    let without = "3q3k/8/8/3n4/8/8/8/3R3K w - - 0 1";
    check_both(with, "d1d5", 300);
    check_both(without, "d1d5", -200);
    // When the pawn takes first the queen declines again: it would be lost to the rook for a pawn.
    check_both(with, "e4d5", 300);
}

/// The first move takes nothing, but the piece it moves can still be lost. Without the pawn the
/// queen wins the rook on d5, and with it the queen would be lost in turn.
#[test]
fn a_quiet_move_is_an_exchange_that_takes_nothing_first() {
    let defended = "3q3k/8/8/8/4P3/8/8/3R3K w - - 0 1";
    let hanging = "3q3k/8/8/8/8/8/8/3R3K w - - 0 1";
    check_both(defended, "d1d5", 0);
    check_both(hanging, "d1d5", -500);
    // Nothing may take a king, and its move is legal, so the square it steps to is safe.
    check_both(hanging, "h1h2", 0);
}

#[test]
fn a_castle_evaluates_to_zero() {
    let b = board("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1");
    for m in generate_legal(&b).iter().filter(|m| m.is_castle()) {
        assert_eq!(see(&b, m), 0, "{}", m.to_uci_chess960());
        assert!(
            see_ge(&b, m, 0) && !see_ge(&b, m, 1),
            "{}",
            m.to_uci_chess960()
        );
    }
}

/// Pawns are listed three times, because a game has more of them than of any other piece.
const MENU: [PieceType; 7] = [
    PieceType::Pawn,
    PieceType::Pawn,
    PieceType::Pawn,
    PieceType::Knight,
    PieceType::Bishop,
    PieceType::Rook,
    PieceType::Queen,
];

/// `from_fen` refuses more pieces than the missing pawns could have promoted to.
fn promotion_allows(cells: &[Option<Piece>; 64], c: Colour, pt: PieceType) -> bool {
    let mut count = [0usize; 6];
    for p in cells.iter().flatten().filter(|p| p.colour() == c) {
        count[p.piece_type().index()] += 1;
    }
    count[pt.index()] += 1;
    let promoted: usize = [
        (PieceType::Queen, 1),
        (PieceType::Rook, 2),
        (PieceType::Bishop, 2),
        (PieceType::Knight, 2),
    ]
    .into_iter()
    .map(|(t, start)| count[t.index()].saturating_sub(start))
    .sum();
    count[PieceType::Pawn.index()] + promoted <= 8
}

/// `None` when the side not to move is in check, which no game can reach.
fn random_placement(rng: &mut Rng) -> Option<Board> {
    let mut cells: [Option<Piece>; 64] = [None; 64];
    let wk = Square::new(u8::try_from(rng.below(64)).expect("fits"));
    let bk = loop {
        let s = Square::new(u8::try_from(rng.below(64)).expect("fits"));
        let df = s.file().index().abs_diff(wk.file().index());
        let dr = s.rank().index().abs_diff(wk.rank().index());
        if s != wk && (df > 1 || dr > 1) {
            break s;
        }
    };
    cells[wk.index()] = Some(Piece::new(Colour::White, PieceType::King));
    cells[bk.index()] = Some(Piece::new(Colour::Black, PieceType::King));
    let n = rng.below(31);
    let mut placed = 0;
    let mut tries = 0;
    while placed < n && tries < 400 {
        tries += 1;
        let s = Square::new(u8::try_from(rng.below(64)).expect("fits"));
        if cells[s.index()].is_some() {
            continue;
        }
        let pt = MENU[rng.below(MENU.len())];
        if pt == PieceType::Pawn && (s.rank() == Rank::One || s.rank() == Rank::Eight) {
            continue;
        }
        let c = if rng.below(2) == 0 {
            Colour::White
        } else {
            Colour::Black
        };
        if !promotion_allows(&cells, c, pt) {
            continue;
        }
        cells[s.index()] = Some(Piece::new(c, pt));
        placed += 1;
    }
    let stm = if rng.below(2) == 0 {
        Colour::White
    } else {
        Colour::Black
    };

    // Set wherever a double push could just have been played beside an enemy pawn, because
    // otherwise no random position would hold an en passant capture.
    let them = stm.flip();
    let mut ep = None;
    for f in 0..8u8 {
        let at =
            |file: u8, rank: Rank| cells[Square::from_file_rank(File::new(file), rank).index()];
        let pawn_rank = Rank::Four.relative(them);
        let ep_rank = Rank::Three.relative(them);
        let from_rank = Rank::Two.relative(them);
        if at(f, pawn_rank) != Some(Piece::new(them, PieceType::Pawn))
            || at(f, ep_rank).is_some()
            || at(f, from_rank).is_some()
        {
            continue;
        }
        let beside = |file: u8| at(file, pawn_rank) == Some(Piece::new(stm, PieceType::Pawn));
        if (f > 0 && beside(f - 1)) || (f < 7 && beside(f + 1)) {
            ep = Some(Square::from_file_rank(File::new(f), ep_rank));
            break;
        }
    }

    let mut placement = String::new();
    for r in (0..8).rev() {
        let mut empty = 0;
        for f in 0..8 {
            let s = Square::from_file_rank(File::new(f), Rank::new(r));
            match cells[s.index()] {
                Some(p) => {
                    if empty > 0 {
                        placement.push_str(&empty.to_string());
                        empty = 0;
                    }
                    placement.push(p.to_char());
                }
                None => empty += 1,
            }
        }
        if empty > 0 {
            placement.push_str(&empty.to_string());
        }
        if r > 0 {
            placement.push('/');
        }
    }
    let fen = format!(
        "{placement} {} - {} 0 1",
        if stm == Colour::White { "w" } else { "b" },
        ep.map_or("-".to_string(), |s| s.to_string())
    );
    let b = board(&fen);
    if b.opponent_in_check() { None } else { Some(b) }
}

/// Half the time a walk prefers a double push beside an enemy pawn, because chance alone reaches
/// few en passant captures.
fn positions() -> Vec<Board> {
    let mut out: Vec<Board> = support::corpus_fens()
        .iter()
        .map(|f| board(f))
        .filter(|b| !b.opponent_in_check())
        .collect();
    let mut seeds: Vec<String> = vec![START_FEN.to_string()];
    seeds.extend(support::dfrc_arrays().into_iter().map(|(_, _, f)| f));
    seeds.extend(support::ENDGAME_FENS.iter().map(|s| (*s).to_string()));
    let mut rng = Rng::new(0x5EE0_5EE0_5EE0_0001);
    for (i, f) in seeds.iter().enumerate() {
        let seed = board(f);
        assert!(
            !seed.opponent_in_check(),
            "seed {f}: the side not to move is in check"
        );
        let walks = if i > 20 { 12 } else { 4 };
        for _ in 0..walks {
            let mut b = board(f);
            for _ in 0..80 {
                let legal = generate_legal(&b);
                if legal.is_empty() {
                    break;
                }
                let us = b.side_to_move();
                let beside_enemy_pawn: Vec<Move> = legal
                    .iter()
                    .filter(|m| {
                        m.is_double_push() && {
                            let to = m.to_sq();
                            let enemy_pawns = b.pieces(us.flip(), PieceType::Pawn);
                            let rank = to.rank().bb();
                            ((to.bb().east() | to.bb().west()) & rank & enemy_pawns).any()
                        }
                    })
                    .collect();
                let m = if !beside_enemy_pawn.is_empty() && rng.below(2) == 0 {
                    beside_enemy_pawn[rng.below(beside_enemy_pawn.len())]
                } else {
                    legal.as_slice()[rng.below(legal.len())]
                };
                b.play(m);
                out.push(b.duplicate());
            }
        }
    }
    let mut placements = 0;
    while placements < 6000 {
        if let Some(b) = random_placement(&mut rng) {
            out.push(b);
            placements += 1;
        }
    }
    out
}

#[test]
fn the_function_agrees_with_the_play_out_over_the_corpus_and_random_positions() {
    let mut census = Census::default();
    let mut best_compared = 0usize;
    let mut best_skipped = 0usize;
    let mut best_differs = 0usize;
    let mut best_higher = 0usize;
    for b in positions() {
        census.positions += 1;
        if b.in_check() {
            census.in_check_at_root += 1;
        }
        let mut work = b.duplicate();
        let mut none = Census::default();
        for m in generate_legal(&b).iter() {
            let expected = oracle(&mut work, m, false, &mut census);
            let got = see(&b, m);
            assert_eq!(
                got,
                expected,
                "{} {}: see says {got}, the play-out says {expected}",
                fen(&b),
                m.to_uci_chess960()
            );
            // Taking with the cheapest piece is also compared with both sides choosing freely, and
            // the difference is printed, not checked. Squares with many attackers are skipped
            // because every order of captures is tried.
            if m.is_capture() {
                if b.attackers_to(m.to_sq(), b.occupied()).count() > 8 {
                    best_skipped += 1;
                    continue;
                }
                best_compared += 1;
                let optimum = oracle(&mut work, m, true, &mut none);
                if optimum != expected {
                    best_differs += 1;
                    if optimum > expected {
                        best_higher += 1;
                    }
                }
            }
        }
    }
    eprintln!("{census:#?}");
    eprintln!(
        "cheapest-first against free choice by both sides: {best_compared} captures compared \
         ({best_skipped} skipped for having more than eight attackers), {best_differs} differ, \
         {best_higher} of those higher under free choice"
    );

    // Each floor is about half of what these positions reach. If they stopped reaching a case, the
    // test would otherwise pass with nothing checked.
    assert!(census.positions >= 12_000, "{census:#?}");
    assert!(census.in_check_at_root >= 1_500, "{census:#?}");
    assert!(census.captures >= 20_000, "{census:#?}");
    assert!(census.castles >= 300, "{census:#?}");
    assert!(census.en_passant >= 90, "{census:#?}");
    assert!(census.promotes_first >= 2_000, "{census:#?}");
    assert!(census.promotes_later >= 2_000, "{census:#?}");
    assert!(census.x_rays >= 8_000, "{census:#?}");
    assert!(census.pinned >= 1_400, "{census:#?}");
    assert!(census.barred_by_check >= 600, "{census:#?}");
    assert!(census.king_refused >= 3_500, "{census:#?}");
    assert!(census.king_recaptures >= 10_000, "{census:#?}");
    assert!(census.declined >= 13_000, "{census:#?}");
    assert!(census.longest >= 6, "{census:#?}");
}

/// One move on from each corpus position, which is where a search first asks about exchanges.
fn corpus_children() -> Vec<Board> {
    let mut out = Vec::new();
    for f in support::corpus_fens() {
        let b = board(&f);
        for m in generate_legal(&b).iter() {
            let mut child = b.duplicate();
            child.play(m);
            out.push(child);
        }
    }
    out
}

/// `see_ge` stops as soon as its answer is certain, so it is compared with `see`, which reads the
/// whole exchange. The three thresholds around the exact value are where stopping too early shows.
#[test]
fn the_threshold_answer_agrees_with_the_exchange_everywhere() {
    let (mut moves, mut asked, mut above) = (0usize, 0usize, 0usize);
    for b in positions().into_iter().chain(corpus_children()) {
        for m in generate_legal(&b).iter() {
            if !m.is_noisy() && !m.is_castle() {
                continue;
            }
            moves += 1;
            let exact = see(&b, m);
            let sweep = (-1000..=1000).step_by(50);
            for t in sweep.chain([exact - 1, exact, exact + 1]) {
                let want = exact >= t;
                assert_eq!(
                    see_ge(&b, m, t),
                    want,
                    "{} {} at {t}: the exchange is {exact}",
                    fen(&b),
                    m.to_uci_chess960()
                );
                asked += 1;
                above += usize::from(want);
            }
        }
    }
    assert!(moves >= 30_000, "only {moves} moves asked");
    assert!(
        above > asked / 4 && above < asked * 3 / 4,
        "{above} of {asked} answers true, too few of one kind to tell"
    );
}
