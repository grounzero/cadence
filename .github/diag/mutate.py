"""Moves one guard away, by name, for a scratch reading of which tests notice."""

import sys

NODE = "engine/src/search/node.rs"
QUIESCE = "engine/src/search/quiesce.rs"
MUTANTS = {
    "stalemate-reverse-futility": (
        NODE,
        "            return unless_stalemate(board, bound);\n",
        "            return bound;\n",
    ),
    "stalemate-null-move": (
        NODE,
        "            return unless_stalemate(board, score);\n",
        "            return score;\n",
    ),
    "repetition-node": (
        NODE,
        "        if board.is_repetition() || board.is_insufficient_material() {\n",
        "        if board.is_insufficient_material() {\n",
    ),
    "repetition-quiescence": (
        QUIESCE,
        "        if board.is_repetition() || board.is_insufficient_material() {\n",
        "        if board.is_insufficient_material() {\n",
    ),
    "insufficient-node": (
        NODE,
        "        if board.is_repetition() || board.is_insufficient_material() {\n",
        "        if board.is_repetition() {\n",
    ),
    "insufficient-quiescence": (
        QUIESCE,
        "        if board.is_repetition() || board.is_insufficient_material() {\n",
        "        if board.is_repetition() {\n",
    ),
    "ninety-nine-late-move": (
        NODE,
        "                .filter(|_| clock_open);\n",
        "                .filter(|_| true);\n",
    ),
    "ninety-nine-futility": (
        NODE,
        "let futile = !pv && clock_open && futile_node(",
        "let futile = !pv && futile_node(",
    ),
    "ninety-nine-stand-pat": (
        QUIESCE,
        "            let stand_pat = stand_pat_at(board, raw + correction);\n",
        "            let stand_pat = raw + correction;\n",
    ),
    "stored-clock": (
        "engine/src/search/node/lookup.rs",
        "        if hit.score == MOVE_ONLY\n"
        "            || clock >= CUTOFF_CLOCK\n"
        "            || u32::from(clock) + line_plies(u32::from(hit.depth)) >= 100\n"
        "        {\n",
        "        if hit.score == MOVE_ONLY || clock == u8::MAX {\n",
    ),
    "stalemate-stand-pat": (
        QUIESCE,
        "                if !has_legal_move(board) {\n"
        "                    return DRAW;\n"
        "                }\n"
        "                let value = if S::SOFT_STAND_PAT",
        "                let value = if S::SOFT_STAND_PAT",
    ),
    "last-ply-no-move": (
        QUIESCE,
        "        if !has_legal_move(board) {\n"
        "            return if board.in_check() {\n"
        "                mated_in(ply)\n"
        "            } else {\n"
        "                DRAW\n"
        "            };\n"
        "        }\n"
        "        if board.halfmove_clock() >= 100 {\n",
        "        if board.halfmove_clock() >= 100 {\n",
    ),
    "hundred-reverse-futility": (
        "engine/src/search/pruning.rs",
        "+ line_plies(depth) >= 100 {\n            return None;",
        "+ line_plies(depth) >= 1000 {\n            return None;",
    ),
    "hundred-capture-probe": (
        "engine/src/search/node/probcut.rs",
        "if board.halfmove_clock() >= 100 {\n            return None;",
        "if board.halfmove_clock() >= 200 {\n            return None;",
    ),
    "hundred-null-move": (
        "engine/src/search/node/null_move.rs",
        "&& board.halfmove_clock() < 100;",
        "&& board.halfmove_clock() < 200;",
    ),
    "hundred-quiescence": (
        QUIESCE,
        "            if board.halfmove_clock() >= 100 {\n"
        "                return DRAW;\n"
        "            }\n"
        "            // Corrected as the main search's",
        "            // Corrected as the main search's",
    ),
    "lost-skip": (
        NODE,
        "                if !lost\n                    && (self.futile(",
        "                if true\n                    && (self.futile(",
    ),
    "hundred-node": (
        NODE,
        "        if board.halfmove_clock() >= 100 {\n"
        "            return DRAW;\n"
        "        }\n"
        "\n"
        "        // At the ninety-ninth",
        "        // At the ninety-ninth",
    ),
}


def main() -> None:
    if sys.argv[1] == "--list":
        print(" ".join(MUTANTS))
        return
    path, old, new = MUTANTS[sys.argv[1]]
    with open(path, encoding="utf-8") as f:
        text = f.read()
    if text.count(old) != 1:
        sys.exit(f"{sys.argv[1]}: {text.count(old)} places in {path}")
    with open(path, "w", encoding="utf-8") as f:
        f.write(text.replace(old, new))


main()
