#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Each bench position searched to fixed depths over UCI by each build: whether its bestmove names a
ponder move, and how long its last principal variation is.

    ponder_moves.py POSITIONS_FILE LABEL=BINARY ...
"""
import subprocess
import sys

DEPTHS = [8, 10, 13]


def run(path, fens):
    p = subprocess.Popen([path], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1)

    def send(line):
        p.stdin.write(line + "\n")
        p.stdin.flush()

    def until(prefix):
        lines = []
        while True:
            line = p.stdout.readline()
            if not line:
                raise RuntimeError("the engine closed its output")
            lines.append(line.strip())
            if line.startswith(prefix):
                return lines

    send("uci")
    until("uciok")
    send("setoption name Hash value 16")
    rows = []
    for fen in fens:
        for depth in DEPTHS:
            send("ucinewgame")
            send("isready")
            until("readyok")
            send(f"position fen {fen}")
            send(f"go depth {depth}")
            lines = until("bestmove")
            best = lines[-1].split()
            pv_len = 0
            for line in lines:
                t = line.split()
                if t[:1] == ["info"] and "pv" in t and "score" in t:
                    pv_len = len(t) - t.index("pv") - 1
            rows.append((fen, depth, "ponder" in best, pv_len))
    send("quit")
    p.wait(timeout=10)
    return rows


if __name__ == "__main__":
    fens = [l.strip() for l in open(sys.argv[1]) if l.strip() and not l.startswith("#")]
    for arg in sys.argv[2:]:
        label, path = arg.split("=", 1)
        rows = run(path, fens)
        for depth in DEPTHS:
            at = [r for r in rows if r[1] == depth]
            none = [r for r in at if not r[2]]
            short = [r for r in at if r[3] < 2]
            print(f"SUMMARY | {label} | depth {depth} | {len(at)} searches | {len(none)} without a "
                  f"ponder move | {len(short)} with a one-move line", flush=True)
            for r in none:
                print(f"NOPONDER | {label} | depth {depth} | pv {r[3]} | {r[0]}", flush=True)
