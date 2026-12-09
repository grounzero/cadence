#!/usr/bin/env python3
"""A scratch reading on hosted runners, never merged.

One game's positions searched to a fixed depth, each in a fresh process ("fresh"), or the engine's
own moves replayed in one process at the depths the game logged so the table carries ("game")."""

import json
import subprocess
import sys
import time

CAP_S = 900


def engine(path):
    p = subprocess.Popen([path], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1)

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
    return p, send, wait


def search(p, send, wait, moves, depth):
    send("position startpos moves " + " ".join(moves))
    send("isready")
    wait("readyok")
    start = time.monotonic()
    send(f"go depth {depth}")
    iters, stopped = [], False
    while True:
        line = p.stdout.readline()
        if not line:
            raise SystemExit("engine exited")
        if not stopped and time.monotonic() - start > CAP_S:
            send("stop")
            stopped = True
        t = line.split()
        if t[:2] == ["info", "depth"] and "pv" in t and "score" in t:
            k = t.index("score")
            kind, value = t[k + 1], int(t[k + 2])
            bound = t[k + 3] if k + 3 < len(t) and t[k + 3] in ("lowerbound", "upperbound") else ""
            pv = t[t.index("pv") + 1:]
            iters.append({"depth": int(t[2]), "kind": kind, "value": value, "bound": bound,
                          "nodes": int(t[t.index("nodes") + 1]), "time": int(t[t.index("time") + 1]),
                          "pv": " ".join(pv)})
        if t and t[0] == "bestmove":
            return {"best": t[1], "stopped": stopped, "wall": round(time.monotonic() - start, 1),
                    "iters": iters}


def main():
    game = json.load(open(sys.argv[1]))
    mode, path = sys.argv[2], sys.argv[4]
    moves = game["moves"]
    plies = {p["ply"]: p for p in game["plies"]}
    if mode == "fresh":
        # Each entry is how many plies are played before the position is searched.
        for n in [int(x) for x in sys.argv[3].split(",")]:
            p, send, wait = engine(path)
            r = search(p, send, wait, moves[:n], 34)
            send("quit")
            p.wait()
            nxt = plies.get(n + 1, {})
            print("REC " + json.dumps({"mode": mode, "played": n, "to_move": "w" if n % 2 == 0 else "b",
                                       "game_next": nxt.get("san"), **r}), flush=True)
    else:
        first, last = [int(x) for x in sys.argv[3].split("-")]
        p, send, wait = engine(path)
        for ply in range(1, len(moves) + 1):
            g = plies[ply]
            if g["side"] != "w" or g["book"] or not first <= g["number"] <= last:
                continue
            r = search(p, send, wait, moves[:ply - 1], g["depth"])
            print("REC " + json.dumps({"mode": mode, "number": g["number"], "game_move": g["uci"],
                                       "game_score": g["score"], "game_depth": g["depth"], **r}), flush=True)
        send("quit")
        p.wait()


if __name__ == "__main__":
    main()
