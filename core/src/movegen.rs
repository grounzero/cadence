// SPDX-License-Identifier: GPL-3.0-or-later

//! Lists the legal moves of a position. Nothing that uses a list checks it again, so a move that
//! leaves the king in check must never get into one.

use crate::attacks;
use crate::bitboard::Bitboard;
use crate::castling::{CastleSide, ci};
use crate::moves::{Move, MoveList};
use crate::position::Board;
use crate::types::{PieceType, PromoPiece, Rank, Square};

struct Ctx {
    us: crate::types::Colour,
    them: crate::types::Colour,
    occ: Bitboard,
    enemy: Bitboard,
    ksq: Square,
    checkers: Bitboard,
    pinned: Bitboard,
    /// Where a piece other than the king may land. In check, that is only the checking piece's
    /// square and the squares between it and the king.
    targets: Bitboard,
    /// Only pieces standing on these squares are given moves.
    from: Bitboard,
}

/// The search tries moves it rates as equal in the order given here, so changing that order changes
/// its node counts.
#[must_use]
pub fn generate_legal(board: &Board) -> MoveList {
    let mut list = MoveList::new();
    generate::<ALL, false>(board, Bitboard::FULL, &mut list);
    list
}

/// The captures and promotions of [`generate_legal`], in the same order.
#[must_use]
pub fn generate_noisy(board: &Board) -> MoveList {
    let mut list = MoveList::new();
    generate::<NOISY, false>(board, Bitboard::FULL, &mut list);
    list
}

/// Adds the moves of [`generate_legal`] that [`generate_noisy`] leaves out to the end of `list`, in
/// the same order. A search can then put off making them until the noisy moves are not enough.
pub fn append_quiet(board: &Board, list: &mut MoveList) {
    generate::<QUIET, false>(board, Bitboard::FULL, list);
}

/// Does less work than [`generate_legal`], because it stops after the first group of pieces that
/// has a move.
#[must_use]
pub fn has_legal_move(board: &Board) -> bool {
    let mut list = MoveList::new();
    generate::<ALL, true>(board, Bitboard::FULL, &mut list);
    !list.is_empty()
}

/// Generates the moves of one piece only, so that the search can check a move remembered from
/// earlier and try it before making the whole list.
#[must_use]
pub fn is_legal(board: &Board, m: Move) -> bool {
    if m.is_null() || !board.by_colour(board.side_to_move()).contains(m.from_sq()) {
        return false;
    }
    let mut list = MoveList::new();
    generate::<ALL, false>(board, m.from_sq().bb(), &mut list);
    list.contains(m)
}

const ALL: u8 = 0;
const NOISY: u8 = 1;
const QUIET: u8 = 2;

/// `KIND` must only skip moves and never reorder them, because the noisy and the quiet moves must
/// keep the order of the full list. `ANY` returns early, after the first group of pieces that has a
/// move.
fn generate<const KIND: u8, const ANY: bool>(board: &Board, from: Bitboard, list: &mut MoveList) {
    let us = board.side_to_move();
    let them = us.flip();
    let occ = board.occupied();
    let own = board.by_colour(us);
    let enemy = board.by_colour(them);
    let ksq = board.king_square(us);
    let checkers = board.checkers();
    // No move may take a king, or the board would be left without the one `king_square` expects. A
    // game never offers such a move, but a position set up from a FEN can.
    let not_a_king = !board.pieces(them, PieceType::King);

    let occ_without_king = occ.without(ksq);
    let king_targets = kind::<KIND>(!own, enemy) & not_a_king;
    let king_moves = if from.contains(ksq) {
        attacks::king_attacks(ksq)
    } else {
        Bitboard::EMPTY
    };
    for to in king_moves & king_targets {
        if (board.attackers_to(to, occ_without_king) & enemy).is_empty() {
            list.push(capture_or_quiet(ksq, to, enemy));
        }
    }

    // When more than one piece gives check, only a king move helps. This must come before
    // `targets`, which allows for one checking piece.
    if checkers.more_than_one() || (ANY && !list.is_empty()) {
        return;
    }

    let ctx = Ctx {
        us,
        them,
        occ,
        enemy,
        ksq,
        checkers,
        pinned: board.blockers(us) & own,
        from,
        targets: match checkers.lsb() {
            Some(checker) => checkers | attacks::between(ksq, checker),
            None => !own,
        } & not_a_king,
    };

    // Castling is written as the king taking its own rook, but nothing is captured, so it is never
    // noisy.
    if KIND != NOISY && checkers.is_empty() && from.contains(ksq) {
        let layout = board.layout();
        for s in CastleSide::ALL {
            if board.can_castle(us, s)
                && let (Some(kf), Some(rf)) = (
                    layout.king_from[us.index()].get(),
                    layout.rook_from[ci(us, s)].get(),
                )
            {
                list.push(Move::new_castle(kf, rf));
            }
        }
    }

    pieces::<KIND, ANY>(board, &ctx, list);
    if ANY && !list.is_empty() {
        return;
    }
    pawns::<KIND>(board, &ctx, list);
}

/// The squares of `targets` that a move of this kind lands on, for every piece but a pawn.
fn kind<const KIND: u8>(targets: Bitboard, enemy: Bitboard) -> Bitboard {
    match KIND {
        NOISY => targets & enemy,
        QUIET => targets & !enemy,
        _ => targets,
    }
}

fn pieces<const KIND: u8, const ANY: bool>(board: &Board, c: &Ctx, list: &mut MoveList) {
    let targets = kind::<KIND>(c.targets, c.enemy);
    for from in board.pieces(c.us, PieceType::Knight) & !c.pinned & c.from {
        for to in attacks::knight_attacks(from) & targets {
            list.push(capture_or_quiet(from, to, c.enemy));
        }
    }
    if ANY && !list.is_empty() {
        return;
    }
    let queens = board.pieces(c.us, PieceType::Queen);
    for from in (board.pieces(c.us, PieceType::Bishop) | queens) & c.from {
        let mut to_set = attacks::bishop_attacks(from, c.occ) & targets;
        if c.pinned.contains(from) {
            to_set &= attacks::ray(c.ksq, from);
        }
        for to in to_set {
            list.push(capture_or_quiet(from, to, c.enemy));
        }
    }
    if ANY && !list.is_empty() {
        return;
    }
    for from in (board.pieces(c.us, PieceType::Rook) | queens) & c.from {
        let mut to_set = attacks::rook_attacks(from, c.occ) & targets;
        if c.pinned.contains(from) {
            to_set &= attacks::ray(c.ksq, from);
        }
        for to in to_set {
            list.push(capture_or_quiet(from, to, c.enemy));
        }
    }
}

/// A push that promotes is noisy, although it captures nothing.
fn pawns<const KIND: u8>(board: &Board, c: &Ctx, list: &mut MoveList) {
    let promo_rank = Bitboard::rank(Rank::Eight.relative(c.us));
    let start_rank = Bitboard::rank(Rank::Two.relative(c.us));
    let ep = board.ep_square();
    let their_rq = board.pieces(c.them, PieceType::Rook) | board.pieces(c.them, PieceType::Queen);
    let their_bq = board.pieces(c.them, PieceType::Bishop) | board.pieces(c.them, PieceType::Queen);
    for from in board.pieces(c.us, PieceType::Pawn) & c.from {
        let pin_line = if c.pinned.contains(from) {
            attacks::ray(c.ksq, from)
        } else {
            Bitboard::FULL
        };
        let allowed = c.targets & pin_line;
        let from_bb = from.bb();

        let single = from_bb.forward(c.us) & !c.occ;
        if let Some(to) = single.lsb() {
            if allowed.contains(to) {
                if promo_rank.contains(to) {
                    if KIND != QUIET {
                        for p in PromoPiece::ALL {
                            list.push(Move::new_promotion(from, to, p));
                        }
                    }
                } else if KIND != NOISY {
                    list.push(Move::new_quiet(from, to));
                }
            }
            if KIND != NOISY
                && (from_bb & start_rank).any()
                && let Some(to2) = (single.forward(c.us) & !c.occ & allowed).lsb()
            {
                list.push(Move::new_double_push(from, to2));
            }
        }

        if KIND == QUIET {
            continue;
        }
        for to in attacks::pawn_attacks(c.us, from) & c.enemy & allowed {
            if promo_rank.contains(to) {
                for p in PromoPiece::ALL {
                    list.push(Move::new_promotion_capture(from, to, p));
                }
            } else {
                list.push(Move::new_capture(from, to));
            }
        }

        // En passant takes two pawns off their squares at once, which neither `targets` nor the pin
        // line allows for. It is judged instead by whether a rook, bishop or queen can reach the
        // king afterwards.
        if let Some(ep) = ep
            && attacks::pawn_attacks(c.us, from).contains(ep)
        {
            let captured = Square::new(ep.index() as u8 ^ 8);
            // A knight or pawn that gives check still does so after the capture, unless it is the
            // pawn taken. The test of rooks, bishops and queens below would not see it.
            let leaper = (c.checkers & !(their_rq | their_bq)).without(captured);
            if leaper.is_empty() {
                let occ2 = c.occ.without(from).without(captured).with(ep);
                let exposed = (attacks::rook_attacks(c.ksq, occ2) & their_rq)
                    | (attacks::bishop_attacks(c.ksq, occ2) & their_bq);
                if exposed.is_empty() {
                    list.push(Move::new_en_passant(from, ep));
                }
            }
        }
    }
}

#[inline]
fn capture_or_quiet(from: Square, to: Square, enemy: Bitboard) -> Move {
    if enemy.contains(to) {
        Move::new_capture(from, to)
    } else {
        Move::new_quiet(from, to)
    }
}
