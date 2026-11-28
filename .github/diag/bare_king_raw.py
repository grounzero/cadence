#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""One long search of a queen against a bare king, every line the engine prints shown with the wall
time it arrived, for each build named.

    bare_king_raw.py LABEL=BINARY ...
"""
import subprocess
import sys
import time

FEN = "8/2k5/8/8/8/8/1Q6/K7 w - - 0 1"
MOVETIME = 30_000


def run(label, path):
    p = subprocess.Popen([path], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1)

    def send(line):
        p.stdin.write(line + "\n")
        p.stdin.flush()

    def until(prefix):
        while True:
            line = p.stdout.readline()
            if not line:
                raise RuntimeError("the engine closed its output")
            yield line.strip()
            if line.startswith(prefix):
                return

    send("uci")
    for _ in until("uciok"):
        pass
    send("setoption name Threads value 1")
    send("setoption name Hash value 16")
    send("ucinewgame")
    send("isready")
    for _ in until("readyok"):
        pass
    send(f"position fen {FEN}")
    start = time.monotonic()
    send(f"go movetime {MOVETIME}")
    print(f"=== {label}: {path}", flush=True)
    for line in until("bestmove"):
        print(f"{label} +{(time.monotonic() - start) * 1000:8.0f} ms  {line}", flush=True)
    print(f"=== {label}: bestmove after {(time.monotonic() - start) * 1000:.0f} ms", flush=True)
    send("quit")
    p.wait(timeout=10)


if __name__ == "__main__":
    for arg in sys.argv[1:]:
        label, path = arg.split("=", 1)
        run(label, path)
