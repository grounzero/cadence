#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""A drawn game's positions after White's checks, searched over UCI at fixed depths with the game's
moves given, so each build sees the game's own repetition history.

    repetition_game.py GAME.pgn LABEL=BINARY ...
"""
import subprocess
import sys
import threading

import chess
import chess.pgn

# After 33.Qxe6+, after 34.Qf6+, and after 35.Qe6+, the first position's second occurrence.
PLIES = [("after 33.Qxe6+", 65), ("after 34.Qf6+", 67), ("after 35.Qe6+", 69)]
DEPTHS = [16, 22, 28, 34]
CAP_SECONDS = 240


def search(path, moves, depth, only=None):
    p = subprocess.Popen([path], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1)

    def send(line):
        p.stdin.write(line + "\n")
        p.stdin.flush()

    send("uci")
    send("setoption name Threads value 1")
    send("setoption name Hash value 64")
    send("isready")
    while not p.stdout.readline().startswith("readyok"):
        pass
    send("position startpos moves " + " ".join(moves))
    send(f"go depth {depth}" + (f" searchmoves {only}" if only else ""))
    timer = threading.Timer(CAP_SECONDS, lambda: send("stop"))
    timer.start()
    last = ""
    while True:
        line = p.stdout.readline().strip()
        if line.startswith("info depth") and " score " in line:
            last = line
        if line.startswith("bestmove"):
            break
    timer.cancel()
    send("quit")
    p.wait(timeout=10)
    t = last.split()
    get = lambda k: t[t.index(k) + 1] if k in t else "?"
    score = f"{t[t.index('score') + 1]} {t[t.index('score') + 2]}" if "score" in t else "?"
    pv = " ".join(t[t.index("pv") + 1:][:8]) if "pv" in t else ""
    return get("depth"), score, get("time"), pv, line.split()[1]


def main():
    game = chess.pgn.read_game(open(sys.argv[1]))
    ucis = [m.uci() for m in game.mainline_moves()]
    for name, plies in PLIES:
        b = chess.Board()
        for u in ucis[:plies]:
            b.push_uci(u)
        print(f"POSITION | {name} | {b.fen()} | last {ucis[plies - 1]}", flush=True)
    # The walk's choice: after 33...Kf8 34.Qf6+, back with ...Kg8 or on with ...Ke8.
    walk = ucis[:65] + ["g8f8", "e6f6"]
    b = chess.Board()
    for u in walk:
        b.push_uci(u)
    print(f"POSITION | after 33...Kf8 34.Qf6+ | {b.fen()}", flush=True)
    builds = [a for a in sys.argv[2:] if "=" in a]
    for arg in builds:
        label, path = arg.split("=", 1)
        for only in ["f8g8", "f8e8"]:
            for depth in [20, 26, 32]:
                d, score, ms, pv, best = search(path, walk, depth, only)
                print(f"WALK | {label} | only {only} | go depth {depth} | reached {d} | {score} | "
                      f"{ms} ms | pv {pv}", flush=True)
    if "--walk-only" in sys.argv:
        return
    for arg in builds:
        label, path = arg.split("=", 1)
        for name, plies in PLIES:
            for depth in DEPTHS:
                d, score, ms, pv, best = search(path, ucis[:plies], depth)
                print(f"ROW | {label} | {name} | go depth {depth} | reached {d} | {score} | {ms} ms | "
                      f"best {best} | pv {pv}", flush=True)


if __name__ == "__main__":
    main()
