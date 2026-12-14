#!/usr/bin/env python3
"""Which rule makes the free search pass a puzzle's solution by, and what a proved mate's later
iterations cost, for a scratch reading.

Usage:
  puzzle_attrib.py attrib ENGINE PUZZLES.csv DEPTHS.jsonl OUT.jsonl SHARD SHARDS
  puzzle_attrib.py control ENGINE PUZZLES.csv DEPTHS.jsonl OUT.jsonl SHARD SHARDS
  puzzle_attrib.py mates ENGINE PUZZLES.csv RESULTS.jsonl... --out OUT.jsonl

The engine carries scratch switches read from CADENCE_OFF, a bit per rule. For each position where
the solution searched alone scored a pawn or more above the free search's best at a depth both
completed, both are searched again at that depth from an emptied table, with every rule on, with
each rule off in turn, and with all of them off.
"""

import csv
import io
import json
import multiprocessing
import os
import subprocess
import sys

import chess
import chess.pgn

MATE = 100_000
NEAR = MATE - 1_000
MARGIN = 100
CAP = 50_000_000
WORKERS = 4
RULES = [
    ("every rule on", 0),
    ("reverse futility", 1),
    ("null move", 2),
    ("probcut", 4),
    ("internal iterative reductions", 8),
    ("futility", 16),
    ("late move pruning", 32),
    ("late move reductions", 64),
    ("quiescence exchange pruning", 128),
    ("every rule off", 255),
]
# Every rule on and a constant nudged, which moves the whole tree without removing a rule: how
# often a gap closes by chance. Read through the tune build's options.
CONTROLS = [
    ("every rule on", 0, 16, ()),
    ("aspiration delta 28", 0, 16, (("aspiration_delta", 28),)),
    ("aspiration delta 32", 0, 16, (("aspiration_delta", 32),)),
    ("history bonus scale 30", 0, 16, (("history_bonus_scale", 30),)),
    ("history bonus scale 34", 0, 16, (("history_bonus_scale", 34),)),
]


class Engine:
    def __init__(self, path, off, hash_mb=16, options=()):
        env = dict(os.environ, CADENCE_OFF=str(off))
        self.p = subprocess.Popen(
            [path], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1, env=env
        )
        self.send("uci")
        self.until("uciok")
        self.send(f"setoption name Hash value {hash_mb}")
        for name, value in options:
            self.send(f"setoption name {name} value {value}")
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

    def go(self, board, limit, only=None):
        self.send("ucinewgame")
        self.send("isready")
        self.until("readyok")
        root = board.root()
        head = "position startpos" if root == chess.Board() else f"position fen {root.fen()}"
        moves = " ".join(m.uci() for m in board.move_stack)
        self.send(head + (f" moves {moves}" if moves else ""))
        self.send(f"go {limit}" + (f" searchmoves {only}" if only else ""))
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
            nodes = int(t[t.index("nodes") + 1]) if "nodes" in t else None
            first = t[t.index("pv") + 1] if "pv" in t and t.index("pv") + 1 < len(t) else None
            iterations.append([depth, value, nodes, first])
        return lines[-1].split()[1], iterations


def histories(puzzles):
    with open(puzzles, newline="") as f:
        return {r["PuzzleId"]: r["PGN"] for r in csv.DictReader(f)}


def board_at(pgn, moves, ply):
    board = chess.pgn.read_game(io.StringIO(pgn)).end().board()
    for m in moves[:ply]:
        board.push_uci(m)
    return board


def first_gap(rec):
    free = {d: (v, first) for d, v, n, first in rec["free_iterations"] if d is not None and d < 200}
    alone = {d: v for d, v, n, first in rec["alone_iterations"] if d is not None and d < 200}
    for d in sorted(set(free) & set(alone)):
        fv, first = free[d]
        if first == rec["want"]:
            continue
        av = alone[d]
        if av - fv >= MARGIN or (av >= NEAR and fv < NEAR):
            return d
    return None


ENGINES = {}
PATH = None


def engine(off, hash_mb=16, options=()):
    if (off, hash_mb, options) not in ENGINES:
        ENGINES[(off, hash_mb, options)] = Engine(PATH, off, hash_mb, options)
    return ENGINES[(off, hash_mb, options)]


def init(path, configs):
    global PATH, CONFIGS
    PATH = path
    CONFIGS = configs


CONFIGS = None


def attribute(task):
    rec, moves, pgn, depth = task
    board = board_at(pgn, moves, rec["ply"])
    out = {"id": rec["id"], "rating": rec["rating"], "ply": rec["ply"], "want": rec["want"],
           "depth": depth, "fen": board.fen(), "rules": []}
    for name, off, hash_mb, options in CONFIGS:
        e = engine(off, hash_mb, options)
        free, free_it = e.go(board, f"depth {depth} nodes {CAP}")
        alone, alone_it = e.go(board, f"depth {depth} nodes {CAP}", only=rec["want"])
        f, a = (free_it[-1] if free_it else None), (alone_it[-1] if alone_it else None)
        out["rules"].append({
            "rule": name,
            "free": free,
            "free_depth": f[0] if f else None,
            "free_value": f[1] if f else None,
            "free_nodes": f[2] if f else None,
            "alone_depth": a[0] if a else None,
            "alone_value": a[1] if a else None,
            "alone_nodes": a[2] if a else None,
        })
    return out


def mate_cost(task):
    rid, pgn, moves, ply = task
    board = board_at(pgn, moves, ply)
    best, it = engine(0).go(board, "nodes 500000")
    proof = next((n for d, v, n, first in it if v >= NEAR), None)
    proof_depth = next((d for d, v, n, first in it if v >= NEAR), None)
    last = it[-1] if it else [None, None, None, None]
    return {"id": rid, "ply": ply, "proof_nodes": proof, "proof_depth": proof_depth,
            "last_depth": last[0], "last_nodes": last[2], "last_value": last[1]}


def main():
    mode, path, puzzles = sys.argv[1:4]
    pgns = histories(puzzles)
    configs = [(n, o, 16, ()) for n, o in RULES] if mode != "control" else CONTROLS
    if mode in ("attrib", "control"):
        depths, out, shard, shards = sys.argv[4:8]
        tasks = []
        with open(depths) as f:
            for line in f:
                rec = json.loads(line)
                d = first_gap(rec)
                if d is not None:
                    # The puzzle's own moves are recovered from the results through the id.
                    tasks.append([rec, None, pgns[rec["id"]], d])
        results_dir = os.path.dirname(depths)
        moves = {}
        for name in os.listdir(results_dir):
            if name.startswith("results-") and name.endswith(".jsonl"):
                with open(os.path.join(results_dir, name)) as f:
                    for line in f:
                        r = json.loads(line)
                        moves[r["id"]] = r["moves"].split()
        for t in tasks:
            t[1] = moves[t[0]["id"]]
        print(f"{len(tasks)} positions passed by", flush=True)
        tasks.sort(key=lambda t: t[0]["id"])
        work, fn = [tuple(t) for t in tasks[int(shard) :: int(shards)]], attribute
    else:
        args = sys.argv[4:]
        out = args[args.index("--out") + 1]
        work = []
        for p in args[: args.index("--out")]:
            with open(p) as f:
                for line in f:
                    r = json.loads(line)
                    for a in r["budgets"][0]["answers"]:
                        sc = a.get("score", "")
                        if sc.startswith("mate ") and int(sc.split()[1]) > 0:
                            work.append((r["id"], pgns[r["id"]], r["moves"].split(), a["ply"]))
        print(f"{len(work)} searches that proved a mate at 5,000 nodes", flush=True)
        fn = mate_cost
    with multiprocessing.Pool(WORKERS, initializer=init, initargs=(path, configs)) as pool:
        with open(out, "w") as f:
            for rec in pool.imap_unordered(fn, work, chunksize=2):
                f.write(json.dumps(rec) + "\n")
    print("DONE", flush=True)


if __name__ == "__main__":
    main()
