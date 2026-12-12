#!/usr/bin/env python3
# A scratch reading, never merged: games at 3+2 with four threads a side, and for every search how long
# each helper sat returned while the primary still searched.
import random
import subprocess
import sys
import time

import chess

ENGINE, GAMES, SEED, OUT = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4]
BASE_MS, INC_MS = 180_000, 2_000
OPTIONS = (("Threads", 4), ("Hash", 1024), ("Move Overhead", 300))


class Engine:
    def __init__(self):
        self.p = subprocess.Popen(
            [ENGINE], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1
        )
        self.send("uci")
        self.until("uciok")
        for name, value in OPTIONS:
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
        return self.until("readyok")


def score_of(lines):
    for line in reversed(lines):
        words = line.split()
        if "score" in words:
            i = words.index("score")
            kind, value = words[i + 1], int(words[i + 2])
            return value if kind == "cp" else (100_000 if value > 0 else -100_000)
    return 0


def opening(rng):
    board = chess.Board()
    for _ in range(6):
        moves = list(board.legal_moves)
        if not moves:
            break
        board.push(rng.choice(moves))
    return board


def main():
    rng = random.Random(SEED)
    engines = [Engine(), Engine()]
    out = open(OUT, "w")
    lost_on_time = 0
    for game in range(GAMES):
        board = opening(rng)
        start = board.fen()
        moves = []
        for e in engines:
            e.send("ucinewgame")
            e.ready()
        clock = {chess.WHITE: BASE_MS, chess.BLACK: BASE_MS}
        decided = 0
        while not board.is_game_over(claim_draw=True) and len(moves) < 300:
            side = board.turn
            e = engines[0 if side == chess.WHITE else 1]
            e.send(f"position fen {start}" + (f" moves {' '.join(moves)}" if moves else ""))
            w, b = int(clock[chess.WHITE]), int(clock[chess.BLACK])
            began = time.monotonic()
            e.send(f"go wtime {w} btime {b} winc {INC_MS} binc {INC_MS}")
            lines = e.until("bestmove")
            spent = (time.monotonic() - began) * 1000
            # The reading can follow the answer when a watcher gave it, so a ready round collects it.
            lines += e.ready()
            for line in lines:
                if line.startswith("info string helperidle"):
                    words = line.split()
                    main_us = words[3]
                    helpers = words[5:]
                    out.write(f"IDLE {SEED} {game} {len(moves)} {main_us} {' '.join(helpers)}"
                              f" clock {int(clock[side])}\n")
            clock[side] -= spent
            if clock[side] <= 0:
                lost_on_time += 1
                print(f"TIMELOSS seed {SEED} game {game} ply {len(moves)}", flush=True)
                break
            clock[side] += INC_MS
            best = lines[[i for i, l in enumerate(lines) if l.startswith("bestmove")][0]].split()[1]
            moves.append(best)
            board.push_uci(best)
            score = score_of(lines)
            decided = decided + 1 if abs(score) >= 1000 else 0
            if decided >= 10:
                break
        out.flush()
        print(f"GAME seed {SEED} game {game} plies {len(moves)} result {board.result(claim_draw=True)}",
              flush=True)
    for e in engines:
        e.send("quit")
    print(f"DONE seed {SEED} games {GAMES} lost_on_time {lost_on_time}", flush=True)


main()
