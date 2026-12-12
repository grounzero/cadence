#!/usr/bin/env python3
# A scratch reading, never merged: positions whose side to move reported a decided win, searched by
# the engine as it stands (A) and with late move pruning admitted at a decided-win alpha (B).
import subprocess
import sys

import chess

A, B, POSITIONS, GO, TABLES, SHARD, SHARDS = sys.argv[1:8]
SHARD, SHARDS = int(SHARD), int(SHARDS)
DECIDED = 31_487


class Engine:
    def __init__(self, path):
        self.p = subprocess.Popen([path], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
                                  bufsize=1)
        self.send("uci")
        self.until("uciok")
        for name, value in (("Threads", 1), ("Hash", 64), ("SyzygyPath", TABLES)):
            self.send(f"setoption name {name} value {value}")
        self.ready()

    def send(self, line):
        self.p.stdin.write(line + "\n")
        self.p.stdin.flush()

    def until(self, prefix):
        lines = []
        while True:
            line = self.p.stdout.readline()
            if not line:
                raise RuntimeError("engine exited")
            line = line.strip()
            lines.append(line)
            if line.startswith(prefix):
                return lines

    def ready(self):
        self.send("isready")
        self.until("readyok")

    def search(self, fen, go):
        self.send("ucinewgame")
        self.ready()
        self.send(f"position fen {fen}")
        self.send(go)
        lines = self.until("bestmove")
        best = lines[-1].split()[1]
        iters = []
        nodes = 0
        for line in lines:
            w = line.split()
            if w[:1] != ["info"] or "score" not in w or "depth" not in w or "upperbound" in w \
                    or "lowerbound" in w:
                continue
            i = w.index("score")
            kind, value = w[i + 1], int(w[i + 2])
            cp = value if kind == "cp" else (32_000 - abs(value) * 2) * (1 if value > 0 else -1)
            depth = int(w[w.index("depth") + 1])
            if "nodes" in w:
                nodes = int(w[w.index("nodes") + 1])
            iters.append((depth, kind, value, cp))
        return best, iters, nodes


def main():
    rows = [l.strip().split("|") for l in open(POSITIONS) if l.strip()]
    rows = rows[SHARD::SHARDS]
    a, b = Engine(A), Engine(B)
    for n, (fen, reported, depth, pieces) in enumerate(rows):
        ra = a.search(fen, GO)
        rb = b.search(fen, GO)
        out = []
        for tag, (best, iters, nodes) in (("A", ra), ("B", rb)):
            last = iters[-1] if iters else (0, "cp", 0, 0)
            first = next((d for d, _, _, cp in iters if cp >= DECIDED), -1)
            out.append(f"{tag} {best} {last[1]} {last[2]} d{last[0]} first{first} n{nodes}")
        # Whether each engine's move keeps the win, asked of A from the opponent's side.
        keeps = []
        for best in (ra[0], rb[0]):
            if keeps and best == ra[0]:
                keeps.append(keeps[0])
                continue
            board = chess.Board(fen)
            board.push_uci(best)
            if board.is_checkmate():
                keeps.append("mate")
                continue
            if board.is_game_over(claim_draw=True):
                keeps.append("over")
                continue
            _, iters, _ = a.search(board.fen(), GO)
            cp = iters[-1][3] if iters else 0
            keeps.append("keeps" if cp <= -DECIDED else f"drops{cp}")
        print(f"POS {SHARD}.{n} pieces{pieces} rep{reported} | {out[0]} | {out[1]} | "
              f"keepA {keeps[0]} keepB {keeps[1]} | {fen}", flush=True)
    for e in (a, b):
        e.send("quit")


main()
