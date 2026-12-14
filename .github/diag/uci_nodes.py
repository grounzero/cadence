#!/usr/bin/env python3
"""A scratch reading, never merged: every bench position searched over UCI at each node count, from
a fresh game each time, with the clock's fields taken out so two binaries' outputs diff exactly."""

import re
import subprocess
import sys

CLOCK = re.compile(r" (time|nps) \d+")


def main() -> int:
    binary, positions, counts = sys.argv[1], sys.argv[2], [int(n) for n in sys.argv[3].split(",")]
    fens = [
        line.strip()
        for line in open(positions, encoding="ascii")
        if line.strip() and not line.startswith("#")
    ]
    proc = subprocess.Popen(
        [binary], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1
    )

    def send(text: str) -> None:
        proc.stdin.write(text + "\n")
        proc.stdin.flush()

    def until(word: str) -> list[str]:
        lines = []
        while True:
            line = proc.stdout.readline()
            if not line:
                raise SystemExit(f"the engine ended before {word}")
            lines.append(line.rstrip("\n"))
            if line.startswith(word):
                return lines

    send("uci")
    until("uciok")
    for nodes in counts:
        for i, fen in enumerate(fens, 1):
            send("ucinewgame")
            send("isready")
            until("readyok")
            send(f"position fen {fen}")
            send(f"go nodes {nodes}")
            for line in until("bestmove"):
                if line.startswith("info string"):
                    continue
                print(f"{nodes} {i} {CLOCK.sub('', line)}")
    send("quit")
    proc.wait(timeout=30)
    return 0


if __name__ == "__main__":
    sys.exit(main())
