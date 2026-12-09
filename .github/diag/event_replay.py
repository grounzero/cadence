#!/usr/bin/env python3
"""A scratch timing on hosted runners, never merged.

Replays one game's moves for the engine's side with the clocks the game had, in one process so the
table carries over, and prints every iteration line each search reports with the wall time."""

import json
import subprocess
import sys
import time

INC = 8000


def main():
    games = json.load(open(sys.argv[1]))
    game = games[int(sys.argv[2])]
    engine = sys.argv[3]
    p = subprocess.Popen([engine], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1)

    def send(line):
        p.stdin.write(line + "\n")
        p.stdin.flush()

    def wait(token):
        while True:
            line = p.stdout.readline()
            if not line:
                raise SystemExit("engine exited")
            if line.strip() == token:
                return

    send("uci")
    wait("uciok")
    send("setoption name Hash value 256")
    send("setoption name Threads value 1")
    send("ucinewgame")
    send("isready")
    wait("readyok")
    for ask in game["asks"]:
        moves = game["moves"][: ask["ply"]]
        send("position startpos" + (" moves " + " ".join(moves) if moves else ""))
        send("isready")
        wait("readyok")
        start = time.monotonic()
        send(f"go wtime {ask['wtime']} btime {ask['btime']} winc {INC} binc {INC}")
        iters = []
        while True:
            line = p.stdout.readline()
            if not line:
                raise SystemExit("engine exited")
            wall = round((time.monotonic() - start) * 1000)
            t = line.split()
            if t[:2] == ["info", "depth"] and "pv" in t:
                k = t.index("score")
                score = int(t[k + 2]) if t[k + 1] == "cp" else (100000 if int(t[k + 2]) > 0 else -100000)
                pv = t[t.index("pv") + 1] if t.index("pv") + 1 < len(t) else None
                iters.append([int(t[2]), int(t[t.index("time") + 1]), wall, score, pv, int(t[t.index("nodes") + 1])])
            if t and t[0] == "bestmove":
                break
        rec = {"game": game["name"], "number": ask["number"], "us": game["us"],
               "clock": ask["wtime"] if game["us"] == "w" else ask["btime"],
               "took_event": ask["took_ms"], "wall": wall, "best": t[1], "iters": iters}
        print("REC " + json.dumps(rec), flush=True)
    send("quit")
    p.wait()


if __name__ == "__main__":
    main()
