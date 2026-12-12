#!/usr/bin/env python3
# A scratch reading, never merged: the helpers' idle share from the IDLE lines of every job.
import random
import sys
from collections import defaultdict

games = defaultdict(lambda: [0, 0, 0])
rows = []
for path in sys.argv[1:]:
    for line in open(path):
        w = line.split()
        if not w or w[0] != "IDLE":
            continue
        seed, game, main_us = w[1], w[2], int(w[4])
        helpers = [int(x) for x in w[5:w.index("clock")]]
        idle = sum(max(0, main_us - h) for h in helpers)
        g = games[(seed, game)]
        g[0] += idle
        g[1] += main_us * len(helpers)
        g[2] += 1
        rows.append((main_us, idle, len(helpers)))
idle = sum(g[0] for g in games.values())
whole = sum(g[1] for g in games.values())
n = sum(g[2] for g in games.values())
print(f"SUMMARY searches {n} games {len(games)} idle share {idle / whole:.4f}")
rng = random.Random(1)
keys = list(games)
shares = []
for _ in range(2000):
    pick = [games[rng.choice(keys)] for _ in keys]
    shares.append(sum(p[0] for p in pick) / sum(p[1] for p in pick))
shares.sort()
print(f"SUMMARY 95% over games {shares[50]:.4f} to {shares[1949]:.4f}")
some = sum(1 for m, i, h in rows if i > 0.05 * m * h)
print(f"SUMMARY searches with helpers idle over 5% of their time {some} of {n}")
for lo, hi in ((0, 250_000), (250_000, 1_000_000), (1_000_000, 3_000_000), (3_000_000, 10**12)):
    band = [(m, i, h) for m, i, h in rows if lo <= m < hi]
    if band:
        share = sum(i for _, i, _ in band) / sum(m * h for m, _, h in band)
        print(f"SUMMARY primary {lo / 1e6:g} to {hi / 1e6:g} s: {len(band)} searches, idle {share:.4f}")
