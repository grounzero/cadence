#!/usr/bin/env python3
"""Plays a UCI engine through a puzzle file at fixed node budgets, for a scratch reading.

Usage: puzzles.py ENGINE PUZZLES.csv SHARD SHARDS OUT.jsonl

The file has the columns PuzzleId, Rating, PGN and Moves. The PGN's last position is the one
before the opponent's move, the first of Moves; the engine answers every second move after it.
A puzzle is solved when the engine plays every answer of the line, or a different one that mates,
and by first move when its first answer does. Each puzzle and budget starts from an emptied table
and keeps it through its own line, so a result does not depend on the order or the shard.

Where the largest budget misses with a move that does not mate, the position of the miss is
searched again at that budget from an emptied table, once freely and once on the solution's move
alone, so the two scores can be compared from the same root.
"""

import csv
import io
import json
import multiprocessing
import subprocess
import sys
import time

import chess
import chess.pgn

BUDGETS = (5_000, 50_000, 500_000)
WORKERS = 4
MATE = 100_000


class Engine:
    def __init__(self, path, log):
        self.path = path
        self.log = log
        self.start()

    def start(self):
        self.p = subprocess.Popen(
            [self.path],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=self.log,
            text=True,
            bufsize=1,
        )
        self.send("uci")
        self.until("uciok")
        self.send("setoption name Hash value 16")
        self.send("setoption name Threads value 1")
        self.ready()

    def close(self):
        try:
            self.send("quit")
            self.p.wait(timeout=5)
        except Exception:
            self.p.kill()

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

    def ready(self):
        self.send("isready")
        self.until("readyok")

    def new(self):
        self.send("ucinewgame")
        self.ready()

    def go(self, board, nodes, only=None):
        root = board.root()
        head = "position startpos" if root == chess.Board() else f"position fen {root.fen()}"
        moves = " ".join(m.uci() for m in board.move_stack)
        self.send(head + (f" moves {moves}" if moves else ""))
        self.send(f"go nodes {nodes}" + (f" searchmoves {only}" if only else ""))
        lines = self.until("bestmove")
        info = {}
        for line in lines:
            tokens = line.split()
            if tokens[:1] == ["info"] and "score" in tokens and "string" not in tokens:
                info = parse_info(tokens)
        bestmove = lines[-1].split()
        return (bestmove[1] if len(bestmove) > 1 else "(none)"), info


def parse_info(tokens):
    out = {}
    i = 1
    while i < len(tokens):
        t = tokens[i]
        if t in ("depth", "seldepth", "nodes") and i + 1 < len(tokens):
            out[t] = int(tokens[i + 1])
            i += 2
        elif t == "score" and i + 2 < len(tokens):
            kind, value = tokens[i + 1], int(tokens[i + 2])
            out["score"] = f"{kind} {value}"
            out["value"] = value if kind == "cp" else (MATE - abs(value)) * (1 if value > 0 else -1)
            i += 3
            if i < len(tokens) and tokens[i] in ("lowerbound", "upperbound"):
                out["bound"] = tokens[i]
                i += 1
        elif t == "pv":
            out["pv"] = " ".join(tokens[i + 1 : i + 9])
            break
        else:
            i += 1
    return out


def legal(board, uci):
    try:
        return chess.Move.from_uci(uci) in board.legal_moves
    except ValueError:
        return False


def line(engine, start, moves, nodes):
    """The puzzle at one budget: whether it was solved, by first move and whole, and each answer."""
    board = start.copy()
    engine.new()
    out = {"nodes": nodes, "first": None, "full": None, "answers": []}
    for i, want in enumerate(moves):
        if i % 2 == 1:
            best, info = engine.go(board, nodes)
            answer = {"ply": i, "want": want, "best": best, **info}
            ok = best == want
            if not ok:
                if not legal(board, best):
                    answer["illegal"] = True
                else:
                    after = board.copy()
                    after.push_uci(best)
                    ok = after.is_checkmate()
                    answer["mates"] = ok
            out["answers"].append(answer)
            if i == 1:
                out["first"] = ok
            if best != want:
                out["full"] = ok
                if not ok:
                    out["missed_at"] = i
                return out
        board.push_uci(want)
    out["full"] = True
    return out


def shown(engine, start, moves, ply, nodes):
    """The position of a miss searched afresh, freely and on the solution's move alone."""
    board = start.copy()
    for m in moves[:ply]:
        board.push_uci(m)
    engine.new()
    own, own_info = engine.go(board, nodes)
    engine.new()
    forced, forced_info = engine.go(board, nodes, only=moves[ply])
    return {
        "fen": board.fen(),
        "own": own,
        "own_info": own_info,
        "forced": forced,
        "forced_info": forced_info,
    }


ENGINE = None


def init(path, log_dir):
    global ENGINE
    name = multiprocessing.current_process().name.replace(":", "-")
    log = open(f"{log_dir}/stderr-{name}.txt", "w")
    ENGINE = Engine(path, log)


def solve(row):
    global ENGINE
    record = {"id": row["PuzzleId"], "rating": int(row["Rating"]), "budgets": []}
    try:
        game = chess.pgn.read_game(io.StringIO(row["PGN"]))
        start = game.end().board()
        if "FEN" in row and start.fen() != row["FEN"]:
            record["fen_mismatch"] = [start.fen(), row["FEN"]]
        moves = row["Moves"].split()
        record["fen"] = start.fen()
        record["moves"] = row["Moves"]
        for nodes in BUDGETS:
            result = line(ENGINE, start, moves, nodes)
            if nodes == BUDGETS[-1] and "missed_at" in result:
                result["shown"] = shown(ENGINE, start, moves, result["missed_at"], nodes)
            record["budgets"].append(result)
    except Exception as e:  # A crash or a closed engine is itself a result.
        record["error"] = f"{type(e).__name__}: {e}"
        try:
            ENGINE.close()
        except Exception:
            pass
        ENGINE.start()
    return record


def main():
    path, puzzles, shard, shards, out = sys.argv[1:6]
    shard, shards = int(shard), int(shards)
    with open(puzzles, newline="") as f:
        rows = [r for k, r in enumerate(csv.DictReader(f)) if k % shards == shard]
    log_dir = out.rsplit("/", 1)[0] if "/" in out else "."
    began = time.time()
    done = 0
    with multiprocessing.Pool(WORKERS, initializer=init, initargs=(path, log_dir)) as pool:
        with open(out, "w") as f:
            for record in pool.imap_unordered(solve, rows, chunksize=4):
                f.write(json.dumps(record) + "\n")
                f.flush()
                done += 1
                if done % 250 == 0:
                    print(f"{done}/{len(rows)} in {time.time() - began:.0f}s", flush=True)
    print(f"DONE {done} puzzles in {time.time() - began:.0f}s", flush=True)


if __name__ == "__main__":
    main()
