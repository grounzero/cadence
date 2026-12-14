#!/usr/bin/env python3
"""Themes for a puzzle file, and the report of a puzzle run, for a scratch reading.

Usage:
  puzzle_report.py themes PUZZLES.csv < lichess_db_puzzle.csv > themes.csv
  puzzle_report.py report PUZZLES.csv THEMES.csv OUT_DIR RESULTS.jsonl...

Rates are by the whole line and by first move. A miss at the smallest budget is followed through
the larger ones; where the largest misses too, the score of its own move from an emptied table is
compared with the score of the solution's move searched alone, from the side to move.
"""

import collections
import csv
import json
import sys

import chess

MATE = 100_000
NEAR_MATE = MATE - 1_000
PASSED_BY = 100
WINNING = 300


def themes(puzzles):
    with open(puzzles, newline="") as f:
        wanted = {r["PuzzleId"] for r in csv.DictReader(f)}
    out = csv.writer(sys.stdout)
    out.writerow(["PuzzleId", "Themes", "RatingNow"])
    seen = 0
    for r in csv.DictReader(sys.stdin):
        if r["PuzzleId"] in wanted:
            out.writerow([r["PuzzleId"], r["Themes"], r["Rating"]])
            seen += 1
    print(f"THEMES {seen} of {len(wanted)} puzzles in the database", file=sys.stderr)


def pct(k, n):
    return f"{100 * k / n:.1f}" if n else "-"


def band(rating):
    low = max(min(rating // 200 * 200, 2800), 400)
    if rating < 600:
        return "below 600"
    if low >= 2800:
        return "2800 and up"
    return f"{low}-{low + 199}"


def band_key(name):
    return -1 if name.startswith("below") else int(name.split("-")[0].split()[0])


def mates_in_one(board):
    for m in board.legal_moves:
        board.push(m)
        mate = board.is_checkmate()
        board.pop()
        if mate:
            return True
    return False


def classify(record):
    """Why the smallest budget's miss was a miss, and any reason to look for a fault."""
    b5, b50, b500 = record["budgets"]
    tags = []
    if b50["full"]:
        return "solved at 50,000", tags
    if b500["full"]:
        return "solved at 500,000", tags
    shown = b500.get("shown")
    if shown is None:
        return "missed at 500,000 without a fresh search", tags
    own, forced = shown["own_info"].get("value"), shown["forced_info"].get("value")
    if shown["own"] == shown["forced"]:
        return "solved from an emptied table at the miss", tags
    if own is None or forced is None:
        return "no score", tags
    if own >= NEAR_MATE:
        tags.append("claims a mate of its own")
    if own >= WINNING and forced >= WINNING and own < NEAR_MATE:
        tags.append("rates its own move as winning too")
    if forced >= NEAR_MATE and own < NEAR_MATE:
        tags.append("finds the mate only when shown")
    diff = forced - own
    if forced >= NEAR_MATE and own < NEAR_MATE or diff >= PASSED_BY:
        return "passed by: shown the solution, scores it higher", tags
    if diff > 0:
        return "close: shown the solution, scores it a little higher", tags
    return "rated lower: shown the solution, scores it no higher", tags


def report(puzzles, themes_csv, out_dir, paths):
    with open(puzzles, newline="") as f:
        order = [r["PuzzleId"] for r in csv.DictReader(f)]
    theme_of = {}
    with open(themes_csv, newline="") as f:
        for r in csv.DictReader(f):
            theme_of[r["PuzzleId"]] = r["Themes"].split()
    records = {}
    for p in paths:
        with open(p) as f:
            for row in f:
                r = json.loads(row)
                records[r["id"]] = r
    missing = [i for i in order if i not in records]
    errors = [r for r in records.values() if "error" in r]
    ok = [records[i] for i in order if i in records and "error" not in records[i]]
    budgets = [b["nodes"] for b in ok[0]["budgets"]] if ok else []
    lines = []
    say = lines.append

    say("# Puzzle run\n")
    say(f"{len(order)} puzzles, {len(ok)} with results at every budget, {len(errors)} with an "
        f"error, {len(missing)} with no record. Themes from the database for "
        f"{sum(1 for r in ok if r['id'] in theme_of)}.\n")

    say("## Solve rates\n")
    say("| budget | whole line | first move | searches |")
    say("|---|---|---|---|")
    for k, n in enumerate(budgets):
        full = sum(r["budgets"][k]["full"] for r in ok)
        first = sum(bool(r["budgets"][k]["first"]) for r in ok)
        searches = sum(len(r["budgets"][k]["answers"]) for r in ok)
        say(f"| {n:,} | {pct(full, len(ok))}% ({full:,}) | {pct(first, len(ok))}% ({first:,}) "
            f"| {searches:,} |")
    say("")

    def table(title, key_of, sort):
        groups = collections.defaultdict(list)
        for r in ok:
            for key in key_of(r):
                groups[key].append(r)
        say(f"## {title}\n")
        head = " | ".join(f"line {n // 1000}k" for n in budgets)
        head += " | " + " | ".join(f"first {n // 1000}k" for n in budgets)
        say(f"| {title.split()[-1]} | n | {head} |")
        say("|---|---|" + "---|" * (2 * len(budgets)))
        for key in sort(groups):
            g = groups[key]
            full = [pct(sum(r["budgets"][k]["full"] for r in g), len(g))
                    for k in range(len(budgets))]
            first = [pct(sum(bool(r["budgets"][k]["first"]) for r in g), len(g))
                     for k in range(len(budgets))]
            say(f"| {key} | {len(g)} | " + " | ".join(full + first) + " |")
        say("")

    table("By rating band", lambda r: [band(r["rating"])], lambda g: sorted(g, key=band_key))
    table("By theme", lambda r: theme_of.get(r["id"], ["(not in the database)"]),
          lambda g: sorted(g, key=lambda t: (-len(g[t]), t)))

    misses = [r for r in ok if not r["budgets"][0]["full"]]
    classes = collections.Counter()
    tagged = collections.Counter()
    rows = []
    for r in misses:
        cls, tags = classify(r)
        classes[cls] += 1
        for t in tags:
            tagged[t] += 1
        b5, b50, b500 = r["budgets"]
        a5 = b5["answers"][-1]
        shown = b500.get("shown", {})
        own = shown.get("own_info", {}).get("value")
        forced = shown.get("forced_info", {}).get("value")
        rows.append({
            "id": r["id"],
            "rating": r["rating"],
            "themes": " ".join(theme_of.get(r["id"], [])),
            "missed_ply_5k": b5.get("missed_at", ""),
            "want": a5["want"],
            "played_5k": a5["best"],
            "score_5k": a5.get("score", ""),
            "depth_5k": a5.get("depth", ""),
            "line_50k": int(b50["full"]),
            "line_500k": int(b500["full"]),
            "missed_ply_500k": b500.get("missed_at", ""),
            "class": cls,
            "fen_500k_miss": shown.get("fen", ""),
            "own_500k": shown.get("own", ""),
            "own_score": shown.get("own_info", {}).get("score", ""),
            "solution_score": shown.get("forced_info", {}).get("score", ""),
            "difference": forced - own if own is not None and forced is not None else "",
            "tags": "; ".join(tags),
            "url": f"https://lichess.org/training/{r['id']}",
        })
    with open(f"{out_dir}/misses-5000.csv", "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0].keys()) if rows else ["id"])
        w.writeheader()
        w.writerows(rows)

    say(f"## The {len(misses):,} whole-line misses at {budgets[0]:,} nodes\n")
    say("| what the larger budgets showed | puzzles |")
    say("|---|---|")
    for cls, n in classes.most_common():
        say(f"| {cls} | {n} |")
    say("")
    if tagged:
        say("| tag, among those missed at every budget | puzzles |")
        say("|---|---|")
        for t, n in tagged.most_common():
            say(f"| {t} | {n} |")
        say("")

    say("## Worth a look\n")
    flags = collections.defaultdict(list)
    for r in errors:
        flags["error"].append(f"{r['id']}: {r['error']}")
    for r in ok:
        if "fen_mismatch" in r:
            flags["start position differs from the file"].append(r["id"])
        for b in r["budgets"]:
            for a in b["answers"]:
                if a.get("illegal"):
                    flags["illegal or no move"].append(
                        f"{r['id']} at {b['nodes']:,}, ply {a['ply']}, played {a['best']}")
            if b.get("missed_at") is not None:
                board = chess.Board(r["fen"])
                for m in r["moves"].split()[: b["missed_at"]]:
                    board.push_uci(m)
                if mates_in_one(board):
                    flags["missed a mate in one"].append(
                        f"{r['id']} at {b['nodes']:,}, ply {b['missed_at']}, played "
                        f"{b['answers'][-1]['best']}, {board.fen()}")
        if r["budgets"][0]["full"] and not r["budgets"][-1]["full"]:
            flags[f"solved at {budgets[0]:,} and missed at {budgets[-1]:,}"].append(
                f"{r['id']} ({r['rating']})")
        if not r["budgets"][0]["full"]:
            _, tags = classify(r)
            if "finds the mate only when shown" in tags:
                flags[f"finds the mate only when shown, at {budgets[-1]:,}"].append(
                    f"{r['id']} ({r['rating']}), {r['budgets'][-1]['shown']['fen']}")
    with open(f"{out_dir}/flags.txt", "w") as f:
        for kind, items in flags.items():
            for item in items:
                f.write(f"{kind}\t{item}\n")
    if not flags:
        say("Nothing.")
    for kind, items in flags.items():
        say(f"### {kind}: {len(items)}\n")
        for item in items[:20]:
            say(f"- {item}")
        if len(items) > 20:
            say(f"- and {len(items) - 20} more, in flags.txt")
        say("")
    with open(f"{out_dir}/report.txt", "w") as f:
        f.write("\n".join(lines) + "\n")
    print("\n".join(lines))


if __name__ == "__main__":
    if sys.argv[1] == "themes":
        themes(sys.argv[2])
    else:
        report(sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5:])
