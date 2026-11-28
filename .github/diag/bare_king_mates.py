#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Bare-king endings searched and played with no tablebases, by two builds of the engine.

For each position and build: the first depth and time at which the search reports a mate, from one
long search; and a game from the position, the engine playing both sides at a fixed time a move,
until mate, stalemate, repetition or the fifty-move limit.

    bare_king_mates.py BASE_BINARY DEV_BINARY
"""
import subprocess
import sys

import chess

POSITIONS = [
    ("KQ v K (bench 23)", "8/2k5/8/8/8/8/1Q6/K7 w - - 0 1"),
    ("KR v K", "8/2k5/8/8/8/8/1R6/K7 w - - 0 1"),
    ("KBN v K", "8/8/8/3k4/8/8/8/1BNK4 w - - 0 1"),
]
SEARCH_MS = 30_000
GAME_MS = [100, 1_000]
MAX_PLIES = 400


class Engine:
    def __init__(self, path):
        self.p = subprocess.Popen([path], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
                                  bufsize=1)
        self.send("uci")
        self.until("uciok")
        self.send("setoption name Threads value 1")
        self.send("setoption name Hash value 16")
        self.new_game()

    def send(self, line):
        self.p.stdin.write(line + "\n")
        self.p.stdin.flush()

    def until(self, prefix):
        lines = []
        while True:
            line = self.p.stdout.readline()
            if not line:
                raise RuntimeError("the engine closed its output")
            line = line.strip()
            lines.append(line)
            if line.startswith(prefix):
                return lines

    def new_game(self):
        self.send("ucinewgame")
        self.send("isready")
        self.until("readyok")

    def go(self, fen, moves, ms):
        tail = (" moves " + " ".join(moves)) if moves else ""
        self.send(f"position fen {fen}{tail}")
        self.send(f"go movetime {ms}")
        lines = self.until("bestmove")
        return lines[-1].split()[1], lines

    def quit(self):
        self.send("quit")
        self.p.wait(timeout=10)


def field(tokens, name):
    if name in tokens:
        i = tokens.index(name)
        if i + 1 < len(tokens):
            return tokens[i + 1]
    return None


def mate_search(engine, fen):
    engine.new_game()
    _, lines = engine.go(fen, [], SEARCH_MS)
    first, last = None, None
    for line in lines:
        t = line.split()
        if t[:1] != ["info"] or "score" not in t or "depth" not in t:
            continue
        kind, value = t[t.index("score") + 1], t[t.index("score") + 2]
        last = (field(t, "depth"), kind, value, field(t, "time"))
        if kind == "mate" and int(value) > 0 and first is None:
            first = (field(t, "depth"), value, field(t, "time"))
    return first, last


def play(engine, fen, ms):
    engine.new_game()
    board = chess.Board(fen)
    moves = []
    while True:
        if board.is_checkmate():
            return "mate", len(moves)
        if board.is_stalemate():
            return "stalemate", len(moves)
        if board.is_insufficient_material():
            return "insufficient material", len(moves)
        if board.halfmove_clock >= 100:
            return "fifty-move limit", len(moves)
        if board.is_repetition(3):
            return "repetition", len(moves)
        if len(moves) >= MAX_PLIES:
            return "ply cap", len(moves)
        best, _ = engine.go(fen, moves, ms)
        board.push(chess.Move.from_uci(best))
        moves.append(best)


def main(base, dev):
    out = ["| position | build | first mate: depth, mate in, ms | last line | "
           + " | ".join(f"game at {ms} ms: result, plies" for ms in GAME_MS) + " |",
           "|---|---|---|---|" + "---|" * len(GAME_MS)]
    for name, fen in POSITIONS:
        for label, path in (("main", base), ("branch", dev)):
            engine = Engine(path)
            first, last = mate_search(engine, fen)
            games = [play(engine, fen, ms) for ms in GAME_MS]
            engine.quit()
            first_s = f"{first[0]}, {first[1]}, {first[2]}" if first else "none"
            last_s = f"depth {last[0]} {last[1]} {last[2]} at {last[3]} ms" if last else "none"
            games_s = " | ".join(f"{r}, {n}" for r, n in games)
            row = f"| {name} | {label} | {first_s} | {last_s} | {games_s} |"
            print(row, flush=True)
            out.append(row)
    return "\n".join(out)


if __name__ == "__main__":
    table = main(sys.argv[1], sys.argv[2])
    print()
    print(table)
