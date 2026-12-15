#!/usr/bin/env python3
"""Moves one part of the run-of-checks rule away, for a scratch reading of which test holds it.

Each name is one string replacement that must match exactly one place in its file."""

import sys

NODE = "engine/src/search/node.rs"
DEPTH = "engine/src/search/depth.rs"
NULL = "engine/src/search/node/null_move.rs"

MUTATIONS = {
    # A run never passes one check, so the rule never refuses.
    "no-increment": (NODE, "            before.saturating_add(1)\n", "            1\n"),
    # A quiet move does not end the run.
    "no-reset": (
        NODE,
        "        } else {\n            0\n        };\n",
        "        } else {\n            before\n        };\n",
    ),
    # Both sides' checks are counted as one run.
    "own-ply": (NODE, "self.heuristics.runs[ply.saturating_sub(1)]", "self.heuristics.runs[ply]"),
    # A pass leaves the run an earlier node wrote.
    "null-keeps-run": (NULL, "        self.heuristics.runs[ply + 1] = 0;\n", ""),
    # Any side's second check in a row is refused, ahead or not.
    "no-lead": (DEPTH, "!(run > EXTEND_RUN && checks_from_ahead(board))", "!(run > EXTEND_RUN)"),
    # Every check of a run is extended, as before the rule.
    "no-cap": (DEPTH, "pub const EXTEND_RUN: u8 = 1;", "pub const EXTEND_RUN: u8 = 255;"),
    # The main search passes the table's move by.
    "passed-by": (
        NODE,
        "            Lookup::Search(found) => found,\n",
        "            Lookup::Search(mut found) => {\n"
        "                found.tt_move = Move::NULL;\n"
        "                found\n"
        "            }\n",
    ),
    # Every check from five ahead is refused, the first of a run included.
    "no-first": (DEPTH, "pub const EXTEND_RUN: u8 = 1;", "pub const EXTEND_RUN: u8 = 0;"),
}

name = sys.argv[1]
if name == "none":
    raise SystemExit(0)
path, old, new = MUTATIONS[name]
with open(path) as f:
    text = f.read()
if text.count(old) != 1:
    raise SystemExit(f"{name}: {text.count(old)} places match in {path}")
with open(path, "w") as f:
    f.write(text.replace(old, new))
print(f"moved away: {name}")
