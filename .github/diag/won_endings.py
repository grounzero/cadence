#!/usr/bin/env python3
"""A scratch timing of won endings on hosted runners, never merged.

Each attacker plays the winning side of one position against the same defender at one clock, and
the attacker's moves, nodes and time are printed with the result."""

import random
import sys
import time

import chess
import chess.engine
import chess.syzygy

FIXED = [
    ("kqk-bench", "8/2k5/8/8/8/8/1Q6/K7 w - - 0 1"),
    ("krk-bench", "8/8/8/8/8/2k5/8/R3K3 w - - 0 1"),
    ("kbnk-bench", "8/8/8/8/3k4/8/8/2BNK3 w - - 0 1"),
    ("kpk-bench", "8/8/4k3/8/2K5/8/3P4/8 w - - 0 1"),
]
# Material for White, material for Black, and the least distance to zeroing a drawn position needs.
RANDOM = [
    ("kqk", "KQ", "K", 15),
    ("krk", "KR", "K", 25),
    ("kbnk", "KBN", "K", 50),
    ("kpk", "KP", "K", 9),
    ("kppk", "KPP", "K", 7),
    ("kpkp", "KP", "KP", 7),
]


def random_win(rng, tb, white, black, least):
    while True:
        board = chess.Board(None)
        squares = rng.sample(chess.SQUARES, len(white) + len(black))
        ok = True
        for colour, pieces in ((chess.WHITE, white), (chess.BLACK, black)):
            for letter in pieces:
                square = squares.pop()
                piece = chess.Piece.from_symbol(letter if colour == chess.WHITE else letter.lower())
                # Pawns stay off the last three ranks, so no table past the fixture list is probed.
                if piece.piece_type == chess.PAWN and chess.square_rank(square) not in (1, 2, 3, 4):
                    ok = False
                board.set_piece_at(square, piece)
        board.turn = chess.WHITE
        if not ok or not board.is_valid() or board.is_game_over():
            continue
        try:
            if tb.probe_wdl(board) != 2:
                continue
        except chess.syzygy.MissingTableError:
            continue
        dtz = probe_dtz(tb, board)
        if dtz is None or dtz >= least:
            return board.fen()


def probe_dtz(tb, board):
    try:
        return tb.probe_dtz(board)
    except chess.syzygy.MissingTableError:
        return None


def positions(tb):
    rng = random.Random(20261209)
    out = list(FIXED)
    for name, white, black, least in RANDOM:
        out.append((name + "-random", random_win(rng, tb, white, black, least)))
    return out


def play(attacker, defender, fen, base, inc):
    board = chess.Board(fen)
    us = board.turn
    engines = {
        us: chess.engine.SimpleEngine.popen_uci(attacker),
        not us: chess.engine.SimpleEngine.popen_uci(defender),
    }
    clock = {chess.WHITE: base, chess.BLACK: base}
    nodes = moves = depth = plies = 0
    spent = longest = 0.0
    result = None
    try:
        while result is None:
            if board.is_checkmate():
                result = "mate" if board.turn != us else "mated"
            elif board.is_stalemate():
                result = "stalemate"
            elif board.is_insufficient_material():
                result = "insufficient"
            elif board.halfmove_clock >= 100:
                result = "fifty"
            elif board.is_repetition(3):
                result = "repetition"
            elif plies >= 400:
                result = "cap"
            if result is not None:
                break
            side = board.turn
            limit = chess.engine.Limit(
                white_clock=clock[chess.WHITE],
                black_clock=clock[chess.BLACK],
                white_inc=inc,
                black_inc=inc,
            )
            start = time.monotonic()
            played = engines[side].play(board, limit, info=chess.engine.INFO_BASIC)
            took = time.monotonic() - start
            clock[side] -= took
            if clock[side] < 0:
                result = "attacker-flagged" if side == us else "defender-flagged"
                break
            clock[side] += inc
            if side == us:
                moves += 1
                nodes += played.info.get("nodes", 0)
                depth += played.info.get("depth", 0)
                spent += took
                longest = max(longest, took)
            board.push(played.move)
            plies += 1
    finally:
        for engine in engines.values():
            engine.quit()
    return result, plies, moves, nodes, spent, longest, depth / max(moves, 1), clock[us]


def main():
    index, tables = int(sys.argv[1]), sys.argv[2]
    attackers = sys.argv[3].split(",")
    defender = sys.argv[4]
    with chess.syzygy.open_tablebase(tables) as tb:
        name, fen = positions(tb)[index]
        board = chess.Board(fen)
        wdl, dtz = tb.probe_wdl(board), probe_dtz(tb, board)
    print(f"POSITION {name} {fen} wdl {wdl} dtz {dtz}", flush=True)
    if wdl != 2:
        print(f"SKIP {name}: not a win for the side to move", flush=True)
        return
    for base, inc in ((8.0, 0.08), (40.0, 0.4)):
        for rep in range(2):
            order = attackers if rep % 2 == 0 else list(reversed(attackers))
            for attacker in order:
                label = attacker.split("/")[-1]
                r = play(attacker, defender, fen, base, inc)
                print(
                    f"GAME {name} tc {base:g}+{inc:g} rep {rep} attacker {label} result {r[0]} "
                    f"plies {r[1]} moves {r[2]} nodes {r[3]} time {r[4]:.2f} longest {r[5]:.2f} "
                    f"mean_depth {r[6]:.1f} clock_left {r[7]:.2f}",
                    flush=True,
                )


if __name__ == "__main__":
    main()
