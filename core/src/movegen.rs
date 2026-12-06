// SPDX-License-Identifier: GPL-3.0-or-later

//! Legal, not pseudo-legal: nothing downstream filters the list.

use crate::attacks;
use crate::bitboard::Bitboard;
use crate::castling::{CastleSide, ci};
use crate::mv::{Move, MoveList};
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
    /// In single check, the checker and the squares between it and the king.
    targets: Bitboard,
    /// The squares whose pieces move.
    from: Bitboard,
}

/// In no defined order.
#[must_use]
pub fn generate_legal(board: &Board) -> MoveList {
    let mut list = MoveList::new();
    generate::<false, false>(board, Bitboard::FULL, &mut list);
    list
}

/// [`generate_legal`] into a list the caller keeps, emptied first.
pub fn generate_legal_into(board: &Board, list: &mut MoveList) {
    generate::<false, false>(board, Bitboard::FULL, list);
}

/// The noisy subsequence of [`generate_legal`], in its order.
#[must_use]
pub fn generate_noisy(board: &Board) -> MoveList {
    let mut list = MoveList::new();
    generate::<true, false>(board, Bitboard::FULL, &mut list);
    list
}

/// Stops at the first block of the generator that yields a move.
#[must_use]
pub fn has_legal_move(board: &Board) -> bool {
    let mut list = MoveList::new();
    generate::<false, true>(board, Bitboard::FULL, &mut list);
    !list.is_empty()
}

/// Whether [`generate_legal`] would yield `m`, from the moves of the piece on its origin alone, so
/// a move read from a table can be tried before the list is made.
#[must_use]
pub fn is_legal(board: &Board, m: Move) -> bool {
    is_legal_in(board, m, &mut MoveList::new())
}

/// [`is_legal`] with a list of the caller's to work in, left holding anything.
#[must_use]
pub fn is_legal_in(board: &Board, m: Move, scratch: &mut MoveList) -> bool {
    if m.is_null() || !board.by_colour(board.side_to_move()).contains(m.from_sq()) {
        return false;
    }
    generate::<false, false>(board, m.from_sq().bb(), scratch);
    scratch.contains(m)
}

/// Both generators walk the branches in one order, which is what makes the noisy list a
/// subsequence. `ANY` returns at a block boundary once the list holds a move, and only pieces on
/// `from` move.
fn generate<const NOISY: bool, const ANY: bool>(
    board: &Board,
    from: Bitboard,
    list: &mut MoveList,
) {
    list.clear();
    let us = board.side_to_move();
    let them = us.flip();
    let occ = board.occupied();
    let own = board.by_colour(us);
    let enemy = board.by_colour(them);
    let ksq = board.king_square(us);
    let checkers = board.checkers();
    // A king is never a target; in legal play the mask removes nothing.
    let not_a_king = !board.pieces(them, PieceType::King);

    let occ_without_king = occ.without(ksq);
    let king_targets = (if NOISY { enemy } else { !own }) & not_a_king;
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

    // Double check: only the king can help.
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

    // Never noisy: the destination holds our own rook.
    if !NOISY && checkers.is_empty() && from.contains(ksq) {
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

    pieces::<NOISY, ANY>(board, &ctx, list);
    if ANY && !list.is_empty() {
        return;
    }
    pawns::<NOISY>(board, &ctx, list);
}

fn pieces<const NOISY: bool, const ANY: bool>(board: &Board, c: &Ctx, list: &mut MoveList) {
    let targets = if NOISY {
        c.targets & c.enemy
    } else {
        c.targets
    };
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

/// Noisy: promoting pushes, captures and en passant.
fn pawns<const NOISY: bool>(board: &Board, c: &Ctx, list: &mut MoveList) {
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
                    for p in PromoPiece::ALL {
                        list.push(Move::new_promotion(from, to, p));
                    }
                } else if !NOISY {
                    list.push(Move::new_quiet(from, to));
                }
            }
            if !NOISY
                && (from_bb & start_rank).any()
                && let Some(to2) = (single.forward(c.us) & !c.occ & allowed).lsb()
            {
                list.push(Move::new_double_push(from, to2));
            }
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

        // En passant is verified by occupancy, never by mask.
        if let Some(ep) = ep
            && attacks::pawn_attacks(c.us, from).contains(ep)
        {
            let captured = Square::new(ep.index() as u8 ^ 8);
            // A checker that is not a slider survives the capture unless it is the pawn taken.
            // A slider's check, like any the capture uncovers, is read from the occupancy after it.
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
