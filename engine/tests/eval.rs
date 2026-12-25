// SPDX-License-Identifier: GPL-3.0-or-later

//! The main test swaps the colours of a position and expects its score to change only in sign,
//! which catches a table turned the wrong way round or a term given to one side only. An evaluation
//! that always returned zero would pass that, so other tests check that material and placement
//! count.

mod support;

use cadence_core::position::Board;
use cadence_core::{CastlingRights, Colour, FenStyle, PieceType, START_FEN, generate_legal};
use cadence_engine::eval::{PHASE_MAX, WEIGHTS, evaluate, phase, trace};
use cadence_engine::score::{self, MAX_EVAL, Score, points};
use support::{Rng, board, mirror, mirror_fen};

fn white(board: &Board) -> Score {
    match board.side_to_move() {
        Colour::White => evaluate(board),
        Colour::Black => -evaluate(board),
    }
}

/// Double Fischer Random Chess: each side starts from its own shuffled back rank, so a king or a
/// castling rook may start on another file.
fn is_dfrc(board: &Board) -> bool {
    let layout = board.layout();
    let rights = board.castling_rights();
    for c in Colour::ALL {
        if !rights.any(c) {
            continue;
        }
        if let Some(k) = layout.king_from[c.index()].get()
            && k.file() != cadence_core::types::File::E
        {
            return true;
        }
    }
    layout.rook_from.iter().any(|r| {
        r.get().is_some_and(|sq| {
            sq.file() != cadence_core::types::File::A && sq.file() != cadence_core::types::File::H
        })
    })
}

/// Some walks start from endings, to cover the end of the phase scale, where few pieces are left.
fn positions() -> Vec<Board> {
    let mut out: Vec<Board> = support::corpus_fens().iter().map(|f| board(f)).collect();
    let mut seeds: Vec<String> = vec![START_FEN.to_string()];
    seeds.extend(support::dfrc_arrays().into_iter().map(|(_, _, f)| f));
    seeds.extend(support::ENDGAME_FENS.iter().map(|s| (*s).to_string()));
    let mut rng = Rng::new(0xE7A1_5E7A_1A7E_D001);
    for (i, fen) in seeds.iter().enumerate() {
        // `from_fen` accepts a position where the side not to move is in check, but no game can
        // reach one, so a bad seed is refused here by name.
        let seed = board(fen);
        assert!(
            !seed.opponent_in_check(),
            "seed {fen}: the side not to move is in check"
        );
        // The first 21 seeds are start positions. The few endings after them get more walks to make
        // up for it.
        let walks = if i > 20 { 12 } else { 4 };
        for _ in 0..walks {
            let mut b = board(fen);
            for _ in 0..80 {
                let legal = generate_legal(&b);
                if legal.is_empty() {
                    break;
                }
                b.play(legal.as_slice()[rng.below(legal.len())]);
                out.push(b.duplicate());
            }
        }
    }
    out
}

#[test]
fn the_mirror_is_an_involution_and_preserves_legality() {
    let mut checked = 0;
    for b in positions() {
        let fen = b.to_fen(FenStyle::Shredder);
        let m = mirror(&b);
        let mm = mirror(&m);
        assert_eq!(
            mm.to_fen(FenStyle::Shredder),
            fen,
            "mirror twice is not the identity"
        );
        assert_eq!(m.side_to_move(), b.side_to_move().flip(), "{fen}");
        assert_eq!(m.in_check(), b.in_check(), "{fen}");
        assert_eq!(
            generate_legal(&m).len(),
            generate_legal(&b).len(),
            "{fen} mirrors to {} with a different number of legal moves",
            m.to_fen(FenStyle::Shredder)
        );
        assert_eq!(mirror_fen(&mirror_fen(&fen)), fen);
        checked += 1;
    }
    assert!(checked >= 5000, "only {checked} positions mirrored");
}

#[test]
fn the_evaluation_is_antisymmetric_under_a_colour_flip() {
    let positions = positions();
    let mut total = 0usize;
    let mut rights_live = 0usize;
    let mut dfrc = 0usize;
    let mut opening = 0usize;
    let mut between = 0usize;
    let mut ending = 0usize;
    let mut black_to_move = 0usize;
    for b in &positions {
        let m = mirror(b);
        let fen = b.to_fen(FenStyle::Shredder);
        assert_eq!(
            white(b),
            -white(&m),
            "eval({fen}) = {} but eval(mirror) = {} (mirror {})",
            white(b),
            white(&m),
            m.to_fen(FenStyle::Shredder)
        );
        // `evaluate` scores from the side to move's point of view, so here the two are equal and
        // not opposite.
        assert_eq!(evaluate(b), evaluate(&m), "{fen}");
        assert_eq!(phase(b), phase(&m), "{fen}");

        total += 1;
        if b.castling_rights() != CastlingRights::NONE {
            rights_live += 1;
        }
        if is_dfrc(b) {
            dfrc += 1;
        }
        if b.side_to_move() == Colour::Black {
            black_to_move += 1;
        }
        let p = phase(b);
        assert!((0..=PHASE_MAX).contains(&p), "{fen}: phase {p}");
        if p == PHASE_MAX {
            opening += 1;
        } else if p == 0 {
            ending += 1;
        } else {
            between += 1;
        }
    }
    // The checks above prove little if the positions are all alike, so each kind must be well
    // represented.
    println!(
        "coverage: {total} positions, {rights_live} with rights live, {dfrc} DFRC, \
         {black_to_move} Black to move, phase {PHASE_MAX}/between/0: {opening}/{between}/{ending}"
    );
    assert!(total >= 5000, "only {total} positions");
    assert!(
        rights_live >= 1000,
        "only {rights_live} positions with castling rights live"
    );
    assert!(dfrc >= 500, "only {dfrc} DFRC positions");
    assert!(
        black_to_move >= 2000,
        "only {black_to_move} with Black to move"
    );
    assert!(
        opening >= 200,
        "only {opening} positions at phase {PHASE_MAX}"
    );
    assert!(
        between >= 2000,
        "only {between} positions strictly between the phase ends"
    );
    assert!(ending >= 200, "only {ending} positions at phase 0");
}

/// The most queens or rooks that promoting every pawn can give a side, and then the most material
/// it can, each against a bare king.
const EXTREME: [&str; 6] = [
    "QQQQQQQQ/Q7/8/8/8/8/8/k6K w - - 0 1",
    "qqqqqqqq/q7/8/8/8/8/8/K6k w - - 0 1",
    "RRRRRRRR/RR6/8/8/8/8/8/k6K b - - 0 1",
    "k6K/8/8/8/8/8/qrrbbnn1/qqqqqqqq w - - 0 1",
    "QQQQQQQQ/QRRBBNN1/8/8/8/8/8/k6K b - - 0 1",
    "K6k/8/8/8/8/8/qrrbbnn1/qqqqqqqq w - - 0 1",
];

#[test]
fn the_evaluation_stays_inside_the_evaluation_bound() {
    let mut positions = positions();
    // This bound is short of every tablebase and mate score, so an evaluation inside it can never
    // be taken for one. The search would otherwise prefer it to a real mate or avoid it like one.
    for fen in EXTREME {
        positions.push(board(fen));
    }
    for b in &positions {
        let e = evaluate(b);
        assert!(
            e > -MAX_EVAL && e < MAX_EVAL,
            "{}: {e} is outside ({}, {MAX_EVAL})",
            b.to_fen(FenStyle::Shredder),
            -MAX_EVAL
        );
    }
}

fn without(fen: &str, sq: &str) -> Board {
    let b = board(fen);
    let mut pieces: Vec<(String, char)> = Vec::new();
    for s in cadence_core::Square::all() {
        if let Some(p) = b.piece_at(s)
            && s.to_string() != sq
        {
            pieces.push((s.to_string(), p.to_char()));
        }
    }
    assert!(
        b.piece_at(cadence_core::Square::from_algebraic(sq).expect("square"))
            .is_some()
    );
    let mut rows: Vec<String> = Vec::new();
    for rank in (0..8).rev() {
        let mut row = String::new();
        let mut empty = 0;
        for file in 0..8 {
            let name = format!("{}{}", (b'a' + file) as char, rank + 1);
            match pieces.iter().find(|(s, _)| *s == name) {
                Some((_, c)) => {
                    if empty > 0 {
                        row.push_str(&empty.to_string());
                        empty = 0;
                    }
                    row.push(*c);
                }
                None => empty += 1,
            }
        }
        if empty > 0 {
            row.push_str(&empty.to_string());
        }
        rows.push(row);
    }
    let rest: Vec<&str> = fen.split_whitespace().skip(1).collect();
    board(&format!("{} {}", rows.join("/"), rest.join(" ")))
}

#[test]
fn material_is_counted_and_ordered() {
    assert_eq!(evaluate(&board(START_FEN)), points(0));

    // The FEN has no castling rights, so that a rook can be taken off and it stays valid. The pawn
    // taken off is f7 because that frees no piece, while a centre pawn would also change what the
    // bishop and the queen score for mobility.
    let base = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w - - 0 1";
    let gain = |sq: &str| white(&without(base, sq));
    let (pawn, knight, bishop, rook, queen) =
        (gain("f7"), gain("b8"), gain("c8"), gain("a8"), gain("d8"));
    assert!(pawn > points(0), "a pawn up is worth {pawn}");
    assert!(pawn < knight, "pawn {pawn} vs knight {knight}");
    assert!(pawn < bishop, "pawn {pawn} vs bishop {bishop}");
    assert!(knight < rook, "knight {knight} vs rook {rook}");
    assert!(bishop < rook, "bishop {bishop} vs rook {rook}");
    assert!(rook < queen, "rook {rook} vs queen {queen}");

    // White is the side a pawn down here, so the same value must come back with the other sign.
    let base_b = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR b - - 0 1";
    assert_eq!(white(&without(base_b, "f2")), -pawn);
}

/// The material value plus the average of the piece's square table. A pawn never stands on the
/// first or last rank, so those squares are left out for it.
fn effective(piece: usize) -> (i32, i32) {
    use cadence_engine::eval::{MATERIAL, PST};
    let (squares, n) = if piece == 0 { (8..56, 48) } else { (0..64, 64) };
    let table = &WEIGHTS[PST + 64 * piece..PST + 64 * piece + 64];
    let (mg, eg) = squares.fold((0, 0), |(mg, eg), s| (mg + table[s].mg, eg + table[s].eg));
    let m = WEIGHTS[MATERIAL + piece];
    (m.mg + mg / n, m.eg + eg / n)
}

#[test]
fn every_piece_is_worth_roughly_its_classical_value_in_both_phases() {
    // The bands are wide because only the order of magnitude matters. The values are averages over
    // the board, because one square can change a value a good deal, as a1 and h1 do for the rook.
    let bands = [
        ("pawn", 60..=160),
        ("knight", 250..=400),
        ("bishop", 250..=400),
        ("rook", 400..=650),
        ("queen", 750..=1200),
    ];
    for (piece, (name, band)) in bands.into_iter().enumerate() {
        let (mg, eg) = effective(piece);
        assert!(band.contains(&mg), "{name} middlegame {mg}");
        assert!(band.contains(&eg), "{name} endgame {eg}");
    }
}

#[test]
fn the_phase_spans_the_scale() {
    assert_eq!(phase(&board(START_FEN)), PHASE_MAX);
    assert_eq!(phase(&board("8/1k6/8/8/8/8/6K1/8 w - - 0 1")), 0);
    assert_eq!(phase(&board("8/8/8/4k3/8/8/4P3/4K3 w - - 0 1")), 0);
    // Pawns do not count toward the phase, but pieces do.
    assert!(phase(&without(START_FEN, "d8")) < PHASE_MAX);
    // With the queens off the phase is below its maximum, which would otherwise hide a piece that
    // counted the wrong way.
    let base = "rnb1kbnr/pppppppp/8/8/8/8/PPPPPPPP/RNB1KBNR w - - 0 1";
    let full = phase(&board(base));
    for sq in ["a8", "b8", "c8", "f1", "g1", "h1"] {
        assert!(phase(&without(base, sq)) < full, "{sq}");
    }
    assert_eq!(phase(&without(base, "e7")), full);
    // Promotions can add more material than the start position has, and the phase must then stay at
    // its maximum.
    assert_eq!(
        phase(&board("QQQQQQQQ/Q7/8/8/8/8/8/k6K w - - 0 1")),
        PHASE_MAX
    );
}

#[test]
fn the_evaluation_prefers_a_centralised_knight_and_an_advanced_pawn() {
    // Checks only that the square tables are used and are the right way up for both colours, so
    // fitting them again does not break it.
    let rim = white(&board("4k3/8/8/8/8/8/8/N3K3 w - - 0 1"));
    let centre = white(&board("4k3/8/8/8/3N4/8/8/4K3 w - - 0 1"));
    assert!(centre > rim, "knight a1 {rim} vs d4 {centre}");
    let rim_b = white(&board("n3k3/8/8/8/8/8/8/4K3 w - - 0 1"));
    let centre_b = white(&board("4k3/8/8/3n4/8/8/8/4K3 w - - 0 1"));
    assert!(centre_b < rim_b, "black knight a8 {rim_b} vs d5 {centre_b}");

    let home = white(&board("4k3/8/8/8/8/8/4P3/4K3 w - - 0 1"));
    let seventh = white(&board("4k3/4P3/8/8/8/8/8/4K3 w - - 0 1"));
    assert!(seventh > home, "pawn e2 {home} vs e7 {seventh}");
    let home_b = white(&board("4k3/4p3/8/8/8/8/8/4K3 w - - 0 1"));
    let second_b = white(&board("4k3/8/8/8/8/8/4p3/4K3 w - - 0 1"));
    assert!(second_b < home_b, "black pawn e7 {home_b} vs e2 {second_b}");
}

/// Computed in `i64`, so that nothing overflows here where the evaluation itself does not.
fn from_trace(b: &Board) -> i64 {
    let t = trace(b);
    let (mut mg, mut eg) = (0i64, 0i64);
    for (c, w) in t.coefficients.iter().zip(WEIGHTS.iter()) {
        mg += i64::from(*c) * i64::from(w.mg);
        eg += i64::from(*c) * i64::from(w.eg);
    }
    let p = i64::from(t.phase);
    let max = i64::from(PHASE_MAX);
    (mg * p + eg * (max - p)) / max
}

#[test]
fn the_trace_dotted_with_the_weights_is_the_evaluation() {
    // Fails if a term is added to the evaluation without the trace recording it, or if a weight is
    // read from anywhere but the table.
    let mut positions = positions();
    positions.extend(EXTREME.iter().map(|f| board(f)));
    let bound = i64::from(score::value(score::below(MAX_EVAL)));
    let (mut exact, mut clamped, mut rights_live, mut dfrc) = (0usize, 0usize, 0usize, 0usize);
    for b in &positions {
        let fen = b.to_fen(FenStyle::Shredder);
        assert_eq!(trace(b).phase, phase(b), "{fen}");
        let rebuilt = from_trace(b);
        let evaluated = i64::from(score::value(white(b)));
        if rebuilt.abs() < bound {
            // At this size the evaluation is not clamped, so the two must be exactly equal.
            assert_eq!(rebuilt, evaluated, "{fen}");
            exact += 1;
            if b.castling_rights() != CastlingRights::NONE {
                rights_live += 1;
            }
            if is_dfrc(b) {
                dfrc += 1;
            }
        } else {
            assert_eq!(rebuilt.clamp(-bound, bound), evaluated, "{fen}");
            clamped += 1;
        }
    }
    println!(
        "coverage: {exact} exact, {rights_live} with rights live, {dfrc} DFRC, {clamped} clamped"
    );
    assert!(exact >= 5000, "only {exact} positions compared exactly");
    assert!(
        rights_live >= 1000,
        "only {rights_live} positions with castling rights live"
    );
    assert!(dfrc >= 500, "only {dfrc} DFRC positions");
}

// Pawn structure

/// White's count less Black's of passed pawns on ranks 2 to 7, then of isolated, doubled and
/// connected pawns.
fn pawn_terms(fen: &str) -> ([i32; 6], i32, i32, i32) {
    use cadence_engine::eval::{CONNECTED, DOUBLED, ISOLATED, PASSED};
    let t = trace(&board(fen));
    let mut passed = [0; 6];
    passed.copy_from_slice(&t.coefficients[PASSED..PASSED + 6]);
    (
        passed,
        t.coefficients[ISOLATED],
        t.coefficients[DOUBLED],
        t.coefficients[CONNECTED],
    )
}

#[test]
fn each_pawn_term_counts_what_it_names() {
    // A passed pawn has no enemy pawn ahead of it on its own file or the files beside it. The pawn
    // on d5 is also isolated, with no pawn of its own side on a file beside it.
    assert_eq!(
        pawn_terms("k7/8/8/3P4/8/8/8/7K w - - 0 1"),
        ([0, 0, 0, 1, 0, 0], 1, 0, 0)
    );
    // Black's pawn on d4 has reached its own fifth rank too, so the counts are the same with the
    // sign changed.
    assert_eq!(
        pawn_terms("k7/8/8/8/3p4/8/8/7K w - - 0 1"),
        ([0, 0, 0, -1, 0, 0], -1, 0, 0)
    );
    // An enemy pawn ahead on a file beside it stops a pawn from being passed, and here each stops
    // the other.
    assert_eq!(pawn_terms("k7/2p5/8/3P4/8/8/8/7K w - - 0 1").0, [0; 6]);
    // An enemy pawn that has already gone by does not: d5 is passed on White's fifth rank and c3 on
    // Black's sixth.
    assert_eq!(
        pawn_terms("k7/8/8/3P4/8/2p5/8/7K w - - 0 1").0,
        [0, 0, 0, 1, -1, 0]
    );
    // Only the second pawn on a file counts as doubled. Both pawns are isolated, and both are
    // passed because no enemy pawn stands ahead of either.
    assert_eq!(
        pawn_terms("k7/8/8/8/8/2P5/2P5/7K w - - 0 1"),
        ([1, 1, 0, 0, 0, 0], 2, 1, 0)
    );
    // Two pawns side by side are both connected, but where one defends another only the defended
    // pawn is.
    assert_eq!(pawn_terms("k7/8/8/8/3PP3/8/8/7K w - - 0 1").3, 2);
    assert_eq!(pawn_terms("k7/8/8/8/3P4/4P3/8/7K w - - 0 1").3, 1);
    // The pawn on e3 defends both d4 and f4, so two pawns are connected.
    assert_eq!(pawn_terms("k7/8/8/8/3P1P2/4P3/8/7K w - - 0 1").3, 2);
}

#[test]
fn a_mirrored_position_has_every_pawn_coefficient_negated() {
    use cadence_engine::eval::{PASSED, WEIGHT_COUNT};
    let mut rng = Rng::new(0x9A11_5700_0000_0001);
    let mut checked = 0;
    for fen in support::corpus_fens() {
        let mut b = board(&fen);
        for _ in 0..40 {
            let legal = generate_legal(&b);
            if legal.is_empty() {
                break;
            }
            b.play(legal.as_slice()[rng.below(legal.len())]);
            let (t, m) = (trace(&b), trace(&mirror(&b)));
            for i in PASSED..WEIGHT_COUNT {
                assert_eq!(
                    t.coefficients[i],
                    -m.coefficients[i],
                    "{}",
                    b.to_fen(FenStyle::Shredder)
                );
            }
            checked += 1;
        }
    }
    assert!(checked > 1000, "only {checked} positions");
}

// Mobility

/// How many of White's pieces of this kind have exactly `count` usable squares, less Black's.
fn mobility_at(fen: &str, piece: PieceType, count: usize) -> i32 {
    use cadence_engine::eval::{MOBILITY, MOBILITY_OFFSET};
    trace(&board(fen)).coefficients[MOBILITY + MOBILITY_OFFSET[piece.index()] + count]
}

#[test]
fn each_mobility_table_counts_the_usable_squares() {
    // A square is usable if no piece of the same side stands on it and no enemy pawn attacks it. So
    // the pawn on e6 costs the knight f5 but not e6, and the knight's own pawn costs it c2.
    assert_eq!(
        mobility_at("k7/8/8/8/3N4/8/8/7K w - - 0 1", PieceType::Knight, 8),
        1
    );
    assert_eq!(
        mobility_at("k7/8/4p3/8/3N4/8/8/7K w - - 0 1", PieceType::Knight, 7),
        1
    );
    assert_eq!(
        mobility_at("k7/8/4p3/8/3N4/8/2P5/7K w - - 0 1", PieceType::Knight, 6),
        1
    );
    // A bishop, a rook or a queen stops at the first piece in its way, and a piece of its own side
    // is not counted.
    assert_eq!(
        mobility_at("k7/8/8/8/8/8/8/B6K w - - 0 1", PieceType::Bishop, 7),
        1
    );
    assert_eq!(
        mobility_at("k7/8/8/8/3P4/8/8/B6K w - - 0 1", PieceType::Bishop, 2),
        1
    );
    // The enemy king's square counts too, which makes 14 for the rook. The rook is Black's, so the
    // count is negative.
    assert_eq!(
        mobility_at("7k/8/8/8/8/8/8/r6K w - - 0 1", PieceType::Rook, 14),
        -1
    );
    // A queen can never reach more than 27 squares, so this is the last entry of its table.
    assert_eq!(
        mobility_at("k7/8/8/8/3Q4/8/8/7K w - - 0 1", PieceType::Queen, 27),
        1
    );
}

#[test]
fn every_knight_bishop_rook_and_queen_has_exactly_one_mobility_count() {
    use cadence_engine::eval::{MOBILITY, MOBILITY_LEN, MOBILITY_OFFSET, weight_name};
    for fen in support::corpus_fens() {
        let b = board(&fen);
        let t = trace(&b);
        for pt in [
            PieceType::Knight,
            PieceType::Bishop,
            PieceType::Rook,
            PieceType::Queen,
        ] {
            let at = MOBILITY + MOBILITY_OFFSET[pt.index()];
            let counted: i32 = t.coefficients[at..at + MOBILITY_LEN[pt.index()]]
                .iter()
                .sum();
            let pieces = b.pieces(Colour::White, pt).count().cast_signed()
                - b.pieces(Colour::Black, pt).count().cast_signed();
            assert_eq!(counted, pieces, "{fen} {}", weight_name(at));
        }
    }
    assert_eq!(weight_name(MOBILITY), "mobility.knight.0");
    assert_eq!(
        weight_name(MOBILITY + MOBILITY_OFFSET[2]),
        "mobility.bishop.0"
    );
    assert_eq!(
        weight_name(cadence_engine::eval::ATTACKERS - 1),
        "mobility.queen.27"
    );
}

// King safety

/// Returns the attack table, which counts pieces that reach the squares around the enemy king, and
/// then the shield table, which counts pawns in front of a side's own king. Each holds White's
/// entry less Black's.
fn king_terms(fen: &str) -> (Vec<i32>, Vec<i32>) {
    use cadence_engine::eval::{ATTACKERS, ATTACKERS_LEN, SHIELD, SHIELD_LEN};
    let t = trace(&board(fen));
    (
        t.coefficients[ATTACKERS..ATTACKERS + ATTACKERS_LEN].to_vec(),
        t.coefficients[SHIELD..SHIELD + SHIELD_LEN].to_vec(),
    )
}

/// What a table of `len` entries holds when White's count is `white` and Black's is `black`.
fn counted(len: usize, white: usize, black: usize) -> Vec<i32> {
    let mut out = vec![0; len];
    out[white] += 1;
    out[black] -= 1;
    out
}

#[test]
fn the_attack_table_counts_the_pieces_reaching_the_kings_zone() {
    // A king's zone is its own square and those around it, and from its first two ranks also the
    // three squares ahead of those. So f3 is in the zone of the king on g1, and the knight on e5
    // reaches it.
    assert_eq!(
        king_terms("k7/8/8/4n3/8/8/8/6K1 w - - 0 1").0,
        counted(5, 0, 1)
    );
    // From g2 the zone still reaches a rank further, to the fourth, where the rook on a4 attacks
    // it.
    assert_eq!(
        king_terms("k7/8/8/8/r7/8/6K1/8 w - - 0 1").0,
        counted(5, 0, 1)
    );
    // From g3 the zone ends at the fourth rank, so the rook on a5 reaches none of it. White's rook
    // on b1 does reach the zone of Black's king, which runs down to the sixth rank.
    assert_eq!(
        king_terms("k7/8/8/r7/8/6K1/8/1R6 w - - 0 1").0,
        counted(5, 1, 0)
    );
    // Pawns and kings never count as attackers, though Black's pawn on g4 and king on g3 both reach
    // the zone of White's king here. White's knight on e1 reaches the zone of Black's and counts.
    assert_eq!(
        king_terms("8/8/8/8/6p1/6k1/8/4N1K1 w - - 0 1").0,
        counted(5, 1, 0)
    );
    // A piece counts once, however many squares of the zone it reaches. The queen on g4 reaches
    // four of them and the knight on e5 one, which makes two attackers.
    assert_eq!(
        king_terms("k7/8/8/4n3/6q1/8/6P1/6K1 w - - 0 1").0,
        counted(5, 0, 2)
    );
}

#[test]
fn the_shield_table_counts_the_kings_own_pawns_ahead_on_three_files() {
    // A king's shield is its own pawns ahead of it, on its file and the two beside it: here f2, g2
    // and h2 for White, and none for Black.
    assert_eq!(
        king_terms("k7/8/8/8/8/8/5PPP/6K1 w - - 0 1").1,
        counted(5, 3, 0)
    );
    // Pawns behind the king do not shield it, while a7 shields Black's king.
    assert_eq!(
        king_terms("k7/p7/8/8/8/6K1/5PPP/8 w - - 0 1").1,
        counted(5, 0, 1)
    );
    // Nor do an enemy pawn in front of the king or a pawn of its own two files away.
    assert_eq!(
        king_terms("k7/pp6/8/8/8/6p1/4P3/6K1 w - - 0 1").1,
        counted(5, 0, 2)
    );
    // Two pawns on one file both count, and a king on the edge of the board has only two files to
    // count.
    assert_eq!(
        king_terms("k7/8/8/8/8/7P/6PP/7K w - - 0 1").1,
        counted(5, 3, 0)
    );
    // Taking f7 off the start position leaves Black's king with only d7 and e7 ahead of it. So the
    // pawn's value in `material_is_counted_and_ordered` includes the loss of one shield pawn.
    assert_eq!(
        king_terms("rnbqkbnr/ppppp1pp/8/8/8/8/PPPPPPPP/RNBQKBNR w - - 0 1").1,
        counted(5, 3, 2)
    );
}

#[test]
fn four_or_more_share_the_last_entry_of_each_table() {
    // Five Black pieces reach the zone of White's king: the queen on h4, the rook on f8, the bishop
    // on c5 and both knights.
    assert_eq!(
        king_terms("k4r2/8/8/2b4n/4n2q/8/5PPP/6K1 w - - 0 1").0,
        counted(5, 0, 4)
    );
    // Five pawns shield the king, two of them on the g-file and two on the h-file.
    assert_eq!(
        king_terms("k7/8/8/8/8/6PP/5PPP/6K1 w - - 0 1").1,
        counted(5, 4, 0)
    );
    // Ten knights, the most that promotion can give a side, still use the last entry.
    assert_eq!(
        king_terms("k7/8/2nnnnn1/8/4K3/8/2nnnnn1/8 w - - 0 1").0,
        counted(5, 0, 4)
    );
}

#[test]
fn every_king_has_exactly_one_count_in_each_king_safety_table() {
    use cadence_engine::eval::{ATTACKERS, SHIELD, WEIGHT_COUNT, weight_name};
    for fen in support::corpus_fens() {
        let (attack, shield) = king_terms(&fen);
        for table in [attack, shield] {
            assert_eq!(table.iter().sum::<i32>(), 0, "{fen}");
            assert!(table.iter().filter(|c| **c > 0).count() <= 1, "{fen}");
            assert!(table.iter().all(|c| c.abs() <= 1), "{fen}");
        }
    }
    assert_eq!(weight_name(ATTACKERS), "attackers.0");
    assert_eq!(weight_name(SHIELD), "shield.0");
    assert_eq!(weight_name(WEIGHT_COUNT - 1), "shield.4");
}
