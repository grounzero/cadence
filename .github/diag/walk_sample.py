#!/usr/bin/env python3
"""A scratch reading, never merged: `cadence datagen walk` from two binaries along the line the
first plays from each of a few bench positions, printing every ply where the moves differ and
whether every label agrees."""

import subprocess
import sys


def walk(binary: str, lines: list[str]) -> list[list[str]]:
    out = subprocess.run(
        [binary, "datagen", "walk"], input="\n".join(lines) + "\n", capture_output=True, text=True,
        check=True,
    ).stdout
    return [row.split() for row in out.splitlines() if row.strip()]


def main() -> int:
    main_bin, kept_bin, positions = sys.argv[1], sys.argv[2], sys.argv[3]
    count, plies = int(sys.argv[4]), int(sys.argv[5])
    fens = [
        line.strip()
        for line in open(positions, encoding="ascii")
        if line.strip() and not line.startswith("#")
    ][:count]
    moves: list[list[str]] = [[] for _ in fens]

    def lines_of() -> list[str]:
        return [f"{fen} moves {' '.join(m)}" if m else fen for fen, m in zip(fens, moves)]

    # Each walk prints a row after a line's last move unless the game ended there, and that row's
    # move is the one the first binary plays next.
    for _ in range(plies):
        for number, ply, move, _ in walk(main_bin, lines_of()):
            if int(ply) == len(moves[int(number) - 1]):
                moves[int(number) - 1].append(move)
    lines = lines_of()
    a, b = walk(main_bin, lines), walk(kept_bin, lines)
    assert len(a) == len(b), (len(a), len(b))
    differ = [(x, y) for x, y in zip(a, b) if x[2] != y[2]]
    labels = sum(x[3] != y[3] for x, y in zip(a, b))
    print(f"rows {len(a)}, moves differing {len(differ)}, labels differing {labels}")
    print("line ply | main's move and label | the kept move's walk")
    for x, y in differ:
        print(f"{x[0]} {x[1]} | {x[2]} {x[3]} | {y[2]} {y[3]}")
    print("--- the walk's own output for the first line, as the kept binary prints it")
    for row in b:
        if row[0] == "1":
            print(" ".join(row))
    return 1 if labels else 0


if __name__ == "__main__":
    sys.exit(main())
