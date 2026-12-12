#!/usr/bin/env python3
"""Forty seeded queen against bare king positions, the bench's first among them, then twenty rook
against bare king, White to move, for a scratch reading."""

import random

import chess


def draw(seed, piece, count, first):
    rng = random.Random(seed)
    out = list(first)
    while len(out) < count:
        board = chess.Board(None)
        wk, wp, bk = rng.sample(chess.SQUARES, 3)
        board.set_piece_at(wk, chess.Piece(chess.KING, chess.WHITE))
        board.set_piece_at(wp, chess.Piece(piece, chess.WHITE))
        board.set_piece_at(bk, chess.Piece(chess.KING, chess.BLACK))
        board.turn = chess.WHITE
        if board.is_valid() and not board.is_game_over() and board.fen() not in out:
            out.append(board.fen())
    return out


queens = draw(270, chess.QUEEN, 40, ["8/2k5/8/8/8/8/1Q6/K7 w - - 0 1"])
rooks = draw(271, chess.ROOK, 20, [])
print("\n".join(queens + rooks))
