#!/usr/bin/env python3
"""Bounds the check extension in an engine tree for a scratch reading, never merged.

`line:N` extends only while the child's ply plus its depth stays within the root depth plus N, so a
line takes at most N plies of extension beyond what its reductions gave back. `material:T` extends
no check given by a side at least T pawns of material ahead, counting 1, 3, 3, 5 and 9."""

import sys

root, variant = sys.argv[1], sys.argv[2]
kind, value = variant.split(":")


def edit(path, old, new):
    p = f"{root}/{path}"
    with open(p) as f:
        s = f.read()
    assert s.count(old) == 1, (path, old, s.count(old))
    with open(p, "w") as f:
        f.write(s.replace(old, new))


OLD_FN = """pub fn extension(check: bool, ply: usize, root_depth: u32) -> u32 {
    u32::from(check && ply < EXTEND_WITHIN * root_depth as usize)
}"""

if kind == "line":
    edit("engine/src/search/depth.rs", OLD_FN, f"""pub fn extension(check: bool, ply: usize, depth: u32, root_depth: u32) -> u32 {{
    u32::from(
        check
            && ply < EXTEND_WITHIN * root_depth as usize
            && ply + depth as usize <= root_depth as usize + {int(value)},
    )
}}""")
    edit("engine/src/search/node.rs", "extension(board.in_check(), ply + 1, self.root_depth)",
         "extension(board.in_check(), ply + 1, depth, self.root_depth)")
    edit("engine/src/search/node.rs", "extension(gives_check, ply + 1, self.root_depth)",
         "extension(gives_check, ply + 1, depth, self.root_depth)")
    edit("engine/src/search/root.rs", "extension(board.in_check(), 1, depth)",
         "extension(board.in_check(), 1, depth, depth)")
elif kind == "material":
    edit("engine/src/search/depth.rs", OLD_FN, OLD_FN + f"""

/// Whether the side that gave check is at least the threshold ahead in material.
pub(crate) fn far_ahead(board: &cadence_core::position::Board) -> bool {{
    use cadence_core::{{Colour, PieceType}};
    let value = |c: Colour| -> i64 {{
        [
            (PieceType::Pawn, 1),
            (PieceType::Knight, 3),
            (PieceType::Bishop, 3),
            (PieceType::Rook, 5),
            (PieceType::Queen, 9),
        ]
        .iter()
        .map(|&(pt, v)| i64::from(board.pieces(c, pt).count()) * v)
        .sum()
    }};
    let checked = board.side_to_move();
    value(checked.flip()) - value(checked) >= {int(value)}
}}""")
    edit("engine/src/search/node.rs", "extension(board.in_check(), ply + 1, self.root_depth)",
         "extension(board.in_check() && !crate::search::depth::far_ahead(board), ply + 1, self.root_depth)")
    edit("engine/src/search/node.rs", "extension(gives_check, ply + 1, self.root_depth)",
         "extension(gives_check && !crate::search::depth::far_ahead(board), ply + 1, self.root_depth)")
    edit("engine/src/search/root.rs", "extension(board.in_check(), 1, depth)",
         "extension(board.in_check() && !crate::search::depth::far_ahead(board), 1, depth)")
else:
    raise SystemExit(f"no variant {variant}")
print(f"bounded: {variant}")
