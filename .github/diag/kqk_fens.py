#!/usr/bin/env python3
"""Forty seeded queen against bare king positions, White to move, the bench's first among them."""

import random

import chess

rng = random.Random(270)
out = ["8/2k5/8/8/8/8/1Q6/K7 w - - 0 1"]
while len(out) < 40:
    board = chess.Board(None)
    wk, wq, bk = rng.sample(chess.SQUARES, 3)
    board.set_piece_at(wk, chess.Piece(chess.KING, chess.WHITE))
    board.set_piece_at(wq, chess.Piece(chess.QUEEN, chess.WHITE))
    board.set_piece_at(bk, chess.Piece(chess.KING, chess.BLACK))
    board.turn = chess.WHITE
    if board.is_valid() and not board.is_game_over() and board.fen() not in out:
        out.append(board.fen())
print("\n".join(out))
