#!/usr/bin/env python3
"""Set a scratch build's king bucket count and map: 8 or 16 buckets, each a fixed map over the folded files."""
import pathlib
import re
import sys

MAPS = {
    8: [0, 1, 2, 3, 4, 4, 5, 5, 6, 6, 6, 6] + [7] * 20,
    16: [0, 1, 2, 3, 4, 5, 6, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13, 14, 14, 14, 14] + [15] * 8,
}
n = int(sys.argv[2])
p = pathlib.Path(sys.argv[1], "core/src/features.rs")
s = p.read_text()
s, k = re.subn(r"pub const KING_BUCKETS: usize = 4;", f"pub const KING_BUCKETS: usize = {n};", s)
table = ",\n    ".join(", ".join(str(v) for v in MAPS[n][i:i + 4]) for i in range(0, 32, 4))
s, m = re.subn(r"pub const KING_BUCKET: \[usize; 32\] = \[[^\]]*\];", f"pub const KING_BUCKET: [usize; 32] = [\n    {table},\n];", s)
assert k == 1 and m == 1 and len(MAPS[n]) == 32 and max(MAPS[n]) == n - 1, (k, m)
# The pins fix today's four-bucket map, so a scratch map drops them.
s, pins = re.subn(r"const _: \(\) =\s*assert!\((?:king_bucket|bucketed_feature_index)\([^;]*;\n", "", s)
assert pins > 0, pins
p.write_text(s)
print(f"{p}: {n} king buckets")
