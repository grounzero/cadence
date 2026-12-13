#!/usr/bin/env python3
"""Twenty seeded positions each of queen against king and knight, queen against king and bishop,
queen and pawn against king and pawn, and queen against king and pawn, White to move, for a scratch
reading."""

import random

import chess


def draw(seed, black, count, extra=None):
    rng = random.Random(seed)
    out = []
    while len(out) < count:
        board = chess.Board(None)
        pieces = [(chess.KING, chess.WHITE), (chess.QUEEN, chess.WHITE), (chess.KING, chess.BLACK),
                  (black, chess.BLACK)] + ([extra] if extra else [])
        squares = rng.sample(chess.SQUARES, len(pieces))
        for sq, (pt, colour) in zip(squares, pieces):
            board.set_piece_at(sq, chess.Piece(pt, colour))
        board.turn = chess.WHITE
        pawns_ok = all(chess.square_rank(sq) not in (0, 7) for sq in board.pieces(chess.PAWN, chess.WHITE)
                       | board.pieces(chess.PAWN, chess.BLACK))
        if (pawns_ok and board.is_valid() and not board.is_game_over()
                and not board.is_check() and board.fen() not in out):
            out.append(board.fen())
    return out


rows = draw(272, chess.KNIGHT, 20) + draw(273, chess.BISHOP, 20) \
    + draw(274, chess.PAWN, 20, (chess.PAWN, chess.WHITE)) + draw(275, chess.PAWN, 20)
print("\n".join(rows))
