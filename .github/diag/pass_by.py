#!/usr/bin/env python3
"""Has the main search pass the table's move by, for a scratch reading, never merged."""

import sys

p = f"{sys.argv[1]}/engine/src/search/node.rs"
with open(p) as f:
    s = f.read()
old = "            Lookup::Search(found) => found,\n"
new = "            Lookup::Search(mut found) => {\n                found.tt_move = Move::NULL;\n                found\n            }\n"
assert s.count(old) == 1
with open(p, "w") as f:
    f.write(s.replace(old, new))
print("the table's move is passed by")
