"""Searches positions to the deepest depth the engine iterates to and prints the last info line.

Usage: python3 -I deep.py ENGINE SECONDS FEN...
"""

import subprocess
import sys
import threading
import time


def search(engine, seconds, fen):
    p = subprocess.Popen([engine], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    lines = []

    def read():
        for line in p.stdout:
            lines.append(line.rstrip("\n"))

    t = threading.Thread(target=read, daemon=True)
    t.start()
    p.stdin.write(f"uci\nisready\nposition fen {fen}\ngo depth 256\n")
    p.stdin.flush()
    start = time.time()
    while time.time() - start < seconds and not any(l.startswith("bestmove") for l in lines):
        time.sleep(0.5)
    finished = any(l.startswith("bestmove") for l in lines)
    if not finished:
        p.stdin.write("stop\n")
        p.stdin.flush()
        time.sleep(2)
    p.stdin.write("quit\n")
    p.stdin.flush()
    p.wait(timeout=30)
    infos = [l for l in lines if l.startswith("info depth")]
    last = infos[-1] if infos else "no info line"
    deepest = max((int(l.split()[4]) for l in infos if l.split()[3] == "seldepth"), default=0)
    print(f"DEEP {fen} :: finished {finished} in {time.time() - start:.0f} s, deepest seldepth {deepest}")
    print(f"DEEP-LAST {' '.join(last.split()[:16])}")


def main():
    engine, seconds = sys.argv[1], float(sys.argv[2])
    for fen in sys.argv[3:]:
        search(engine, seconds, fen)


if __name__ == "__main__":
    main()
