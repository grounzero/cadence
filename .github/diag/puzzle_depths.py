#!/usr/bin/env python3
"""Follows each miss of the largest budget through its iterations, for a scratch reading.

Usage: puzzle_depths.py ENGINE PUZZLES_RESULTS.jsonl... --out OUT.jsonl

At the position of each miss, from an emptied table, the free search and the search of the
solution's move alone are run at the largest budget and every iteration's score is kept, and the
free search is run once more at ten times the budget. A solution seen alone at a depth the free
search completed was passed by; one seen alone only deeper needs more depth.
"""

import json
import multiprocessing
import subprocess
import sys

import chess

BUDGET = 500_000
LARGER = 5_000_000
WORKERS = 4
MATE = 100_000


class Engine:
    def __init__(self, path):
        self.p = subprocess.Popen(
            [path], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1
        )
        self.send("uci")
        self.until("uciok")
        self.send("setoption name Hash value 16")
        self.send("setoption name Threads value 1")
        self.send("isready")
        self.until("readyok")

    def send(self, line):
        self.p.stdin.write(line + "\n")
        self.p.stdin.flush()

    def until(self, token):
        lines = []
        while True:
            line = self.p.stdout.readline()
            if not line:
                raise RuntimeError(f"the engine closed its output waiting for {token}")
            line = line.strip()
            lines.append(line)
            if line.split()[:1] == [token]:
                return lines

    def go(self, board, nodes, only=None):
        self.send("ucinewgame")
        self.send("isready")
        self.until("readyok")
        root = board.root()
        head = "position startpos" if root == chess.Board() else f"position fen {root.fen()}"
        moves = " ".join(m.uci() for m in board.move_stack)
        self.send(head + (f" moves {moves}" if moves else ""))
        self.send(f"go nodes {nodes}" + (f" searchmoves {only}" if only else ""))
        lines = self.until("bestmove")
        iterations = []
        for line in lines:
            t = line.split()
            if t[:1] != ["info"] or "score" not in t or "string" in t:
                continue
            k = t.index("score")
            value = int(t[k + 2])
            if t[k + 1] == "mate":
                value = (MATE - abs(value)) * (1 if value > 0 else -1)
            depth = int(t[t.index("depth") + 1]) if "depth" in t else None
            nodes_at = int(t[t.index("nodes") + 1]) if "nodes" in t else None
            first = t[t.index("pv") + 1] if "pv" in t and t.index("pv") + 1 < len(t) else None
            iterations.append([depth, value, nodes_at, first])
        return lines[-1].split()[1], iterations


ENGINE = None


def init(path):
    global ENGINE
    ENGINE = Engine(path)


def follow(target):
    r, ply = target
    board = chess.Board(r["fen"])
    moves = r["moves"].split()
    for m in moves[:ply]:
        board.push_uci(m)
    want = moves[ply]
    free, free_it = ENGINE.go(board, BUDGET)
    alone, alone_it = ENGINE.go(board, BUDGET, only=want)
    larger, larger_it = ENGINE.go(board, LARGER)
    mates = False
    if larger != want:
        after = board.copy()
        after.push_uci(larger)
        mates = after.is_checkmate()
    return {
        "id": r["id"],
        "rating": r["rating"],
        "ply": ply,
        "fen": board.fen(),
        "want": want,
        "free": free,
        "free_iterations": free_it,
        "alone_iterations": alone_it,
        "larger": larger,
        "larger_solves": larger == want or mates,
        "larger_iterations": larger_it,
    }


def main():
    args = sys.argv[1:]
    out = args[args.index("--out") + 1]
    path, results = args[0], [a for a in args[1 : args.index("--out")]]
    targets = []
    for p in results:
        with open(p) as f:
            for line in f:
                r = json.loads(line)
                last = r["budgets"][-1]
                if not last["full"] and "missed_at" in last:
                    targets.append((r, last["missed_at"]))
    targets.sort(key=lambda t: t[0]["id"])
    print(f"{len(targets)} positions", flush=True)
    with multiprocessing.Pool(WORKERS, initializer=init, initargs=(path,)) as pool:
        with open(out, "w") as f:
            for rec in pool.imap_unordered(follow, targets):
                f.write(json.dumps(rec) + "\n")
    print("DONE", flush=True)


if __name__ == "__main__":
    main()
