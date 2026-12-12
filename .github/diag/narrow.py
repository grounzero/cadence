#!/usr/bin/env python3
"""Narrows the material bound on the check extension in an engine tree, for a scratch reading.

Run on a tree that already holds the bound. `lead` keeps it as it is; `bare` refuses only where the
side in check has no piece besides king and pawns; `few:T` where its pieces count T pawns or
fewer; `cap:N` lets a side ahead extend its first N
checks in a row and refuses the rest; `capall:N` drops the material test and refuses any side's
checks past N in a row. Each refusal is counted by whether the side in check still has a piece."""

import sys

root, variant = sys.argv[1], sys.argv[2]


def edit(path, old, new, count=1):
    p = f"{root}/{path}"
    with open(p) as f:
        s = f.read()
    assert s.count(old) == count, (path, old, s.count(old))
    with open(p, "w") as f:
        f.write(s.replace(old, new))


def append(path, text):
    with open(f"{root}/{path}", "a") as f:
        f.write(text)


append("engine/src/lib.rs", """
/// Scratch counters: checks extended, refused with the side in check bare, refused with a piece.
pub static DIAG_EXT: [std::sync::atomic::AtomicU64; 3] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];
""")

if variant == "none":
    print("no bound: the tree as given")
    raise SystemExit(0)

with open(f"{root}/engine/src/search/depth.rs") as f:
    assert "const EXTEND_WITHIN: usize = 2;" in f.read()

if variant == "lead":
    cond = "super::depth::checks_from_ahead(board)"
elif variant == "bare":
    cond = "bare && super::depth::checks_from_ahead(board)"
elif variant.startswith("few:"):
    cond = f"pieces <= {int(variant[4:])} && super::depth::checks_from_ahead(board)"
elif variant.startswith("cap:"):
    cond = f"self.check_run[ply] > {int(variant[4:])} && super::depth::checks_from_ahead(board)"
elif variant.startswith("capall:"):
    cond = f"self.check_run[ply] > {int(variant[7:])}"
else:
    raise SystemExit(f"no variant {variant}")

# The run of checks in a row by the side that just moved, written for every move the search makes.
edit("engine/src/search.rs", "    root_depth: u32,\n", "    root_depth: u32,\n    check_run: [u8; MAX_PLY + 2],\n")
edit("engine/src/search.rs", "            root_depth: 0,\n", "            root_depth: 0,\n            check_run: [0; MAX_PLY + 2],\n")
edit("engine/src/search/node.rs", "        board.make_move_then(m, |key| tt.touch(key));\n",
     """        board.make_move_then(m, |key| tt.touch(key));
        let before = if ply >= 1 { self.check_run[ply - 1] } else { 0 };
        self.check_run[ply + 1] = if board.in_check() { before.saturating_add(1) } else { 0 };
""")
edit("engine/src/search/node/null_move.rs", "        board.make_null_move();\n",
     "        board.make_null_move();\n        self.check_run[ply + 1] = 0;\n")
edit("engine/src/search/node.rs", "    /// A method so the counter is written where the rule runs.\n", f"""    pub(super) fn extend_diag(&mut self, board: &Board, check: bool, ply: usize, root_depth: u32) -> u32 {{
        use cadence_core::PieceType;
        use std::sync::atomic::Ordering::Relaxed;
        if !(check && ply < 2 * root_depth as usize) {{
            return 0;
        }}
        let checked = board.side_to_move();
        let pieces: u32 = [
            (PieceType::Knight, 3),
            (PieceType::Bishop, 3),
            (PieceType::Rook, 5),
            (PieceType::Queen, 9),
        ]
        .iter()
        .map(|&(pt, v)| v * board.pieces(checked, pt).count())
        .sum();
        let bare = pieces == 0;
        if {cond} {{
            crate::DIAG_EXT[if bare {{ 1 }} else {{ 2 }}].fetch_add(1, Relaxed);
            0
        }} else {{
            crate::DIAG_EXT[0].fetch_add(1, Relaxed);
            1
        }}
    }}

    /// A method so the counter is written where the rule runs.
""")
edit("engine/src/search/node.rs", "extension(board, board.in_check(), ply + 1, self.root_depth)",
     "self.extend_diag(board, board.in_check(), ply + 1, self.root_depth)")
edit("engine/src/search/node.rs", "extension(board, gives_check, ply + 1, self.root_depth)",
     "self.extend_diag(board, gives_check, ply + 1, self.root_depth)")
edit("engine/src/search/root.rs", "extension(board, board.in_check(), 1, depth)",
     "self.extend_diag(board, board.in_check(), 1, depth)")
print(f"narrowed: {variant}")
