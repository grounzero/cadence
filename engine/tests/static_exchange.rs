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
use cadence_engine::static_exchange::{see, see_ge, value};
use support::{Rng, board, mirror_fen, mirror_uci};

fn fen(b: &Board) -> String {
    b.to_fen(FenStyle::Shredder)
}

fn mv(b: &Board, uci: &str) -> Move {
    let legal = generate_legal(b);
    parse_uci(&legal, uci).unwrap_or_else(|| panic!("{uci} is not legal in {}", fen(b)))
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

fn play_out(
    b: &mut Board,
    to: Square,
    root_attackers: Bitboard,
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
        .filter(|m| key(m) == cheapest)
        .collect();

    let mut result = i32::MIN;
    for m in tried {
        if !root_attackers.contains(m.from_sq()) {
            census.x_rays += 1;
        }
        if piece_type_at(b, m.from_sq()) == PieceType::King {
            census.king_recaptures += 1;
        }
        if m.is_promotion() {
            census.promotes_later += 1;
        }
        let g = gained(b, m);
        b.make_move(m);
        let reply = play_out(b, to, root_attackers, depth + 1, census);
        b.unmake_move(m);
        result = result.max(g - reply);
    }
    if result < 0 {
        census.declined += 1;
    }
    result.max(0)
}

fn oracle(b: &mut Board, m: Move, census: &mut Census) -> i32 {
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
    if m.is_castle() {
        census.castles += 1;
        return 0;
    }
    let to = m.to_sq();
    let root_attackers = b.attackers_to(to, b.occupied());
    let g = gained(b, m);
    b.make_move(m);
    let reply = play_out(b, to, root_attackers, 1, census);
    b.unmake_move(m);
    g - reply
}

/// The two messages differ because the failures do: either the position is not what its author
/// thought, or the function is wrong.
fn check(b: &Board, uci: &str, expected: i32) {
    let m = mv(b, uci);
    let mut census = Census::default();
    let played = oracle(&mut b.duplicate(), m, &mut census);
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

/// No other test knows what a piece is worth: the play-out reads that from the code it checks.
#[test]
fn exchanges_worked_by_hand_are_worth_what_the_hand_says() {
    for line in WORKED_BY_HAND.lines() {
        let row: Vec<&str> = line.split('|').map(str::trim).collect();
        println!("{}", row[3]);
        check_both(row[0], row[1], row[2].parse().expect("a value"));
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

/// The exchanges worked by hand leave castling to this test.
#[test]
fn the_function_agrees_with_the_play_out_over_the_corpus_and_random_positions() {
    let mut census = Census::default();
    for b in positions() {
        census.positions += 1;
        if b.in_check() {
            census.in_check_at_root += 1;
        }
        let mut work = b.duplicate();
        for m in generate_legal(&b).iter() {
            let expected = oracle(&mut work, m, &mut census);
            let got = see(&b, m);
            assert_eq!(
                got,
                expected,
                "{} {}: see says {got}, the play-out says {expected}",
                fen(&b),
                m.to_uci_chess960()
            );
        }
    }
    eprintln!("{census:#?}");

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
