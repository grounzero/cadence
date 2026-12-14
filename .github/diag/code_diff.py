#!/usr/bin/env python3
"""A scratch reading, never merged: two release binaries compared function by function after
objdump, with every address and layout-dependent operand taken out, so a function whose code did
not change reads equal wherever the linker placed it. Functions are keyed by their raw symbol, so
each copy of a generic is its own; with `--play`, a function whose raw v0 symbol names datagen is
set aside as datagen's, and any other change fails the run."""

import difflib
import re
import subprocess
import sys

HEADER = re.compile(r"^[0-9a-f]+ <(.+)>:$")
LINE = re.compile(r"^\s*[0-9a-f]+:\s+(.*)$")
RIP = re.compile(r"-?0x[0-9a-f]+\(%rip\)")
TARGET = re.compile(r"\b[0-9a-f]+ <")
VENEER = re.compile(r"<e843419@[^>]*>|<__[A-Za-z0-9_]*veneer[^>]*>")
ANON = re.compile(r"<anon\.[0-9a-f]+\.[0-9]+(\+0x[0-9a-f]+)?>")
ADRP = re.compile(r"^adrp\s+(x[0-9]+),")
LOW = re.compile(r"^(add|ldr[a-z]*|str[a-z]*)\s+.*?\[?(x[0-9]+), #(0x[0-9a-f]+|[0-9]+)\]?")
DATAGEN = re.compile(r"Datagen|datagen")
BARE = re.compile(r"\[(x[0-9]+)\]")
PADDING = re.compile(r"^(nop[a-z]*\b.*|cs nop[a-z]*\b.*|xchg\s+%ax,%ax|int3|udf\b.*|data16.*)$")
SYMBOL = re.compile(r"<([^>]+)>")


def normalise(text: str, pages: set[str]) -> str:
    # Both objdump comment styles carry a resolved address and the nearest symbol, which is layout.
    text = text.split("//")[0].split(" # ")[0].split("\t# ")[0].rstrip()
    text = RIP.sub("(%rip)", text)
    text = TARGET.sub("<", text)
    text = VENEER.sub("<veneer>", text)
    text = ANON.sub("<anon>", text)
    m = ADRP.match(text)
    if m:
        pages.add(m.group(1))
        return f"adrp {m.group(1)}, <page>"
    m = LOW.match(text)
    if m and m.group(2) in pages:
        text = text.replace(f"#{m.group(3)}", "#lo12")
    m = BARE.search(text)
    if m and m.group(1) in pages:
        text = text.replace(m.group(0), f"[{m.group(1)}, #lo12]")
    return text


def functions(binary: str) -> dict[str, list[str]]:
    out = subprocess.run(
        ["objdump", "-d", "--no-show-raw-insn", binary], capture_output=True, text=True, check=True
    ).stdout
    found: dict[str, list[str]] = {}
    name, body, pages = None, [], set()
    for line in out.splitlines():
        m = HEADER.match(line)
        if m:
            if name is not None:
                found[name] = body
            name, body, pages = m.group(1), [], set()
            if VENEER.match(f"<{name}>"):
                name = "<veneer>"
            while name in found:
                name += "'"
            continue
        m = LINE.match(line)
        if name is not None and m:
            body.append(normalise(m.group(1), pages))
    if name is not None:
        found[name] = body
    # Alignment padding after a function's last instruction moves with whatever follows it.
    for body in found.values():
        while body and PADDING.match(body[-1]):
            body.pop()
    return {n: b for n, b in found.items() if not n.startswith("<veneer>")}


def skeleton(body: list[str]) -> tuple[tuple[str, ...], list[str]]:
    """The body with each named target replaced by a placeholder, and the targets in order."""
    shape, targets = [], []
    for ins in body:
        m = SYMBOL.search(ins)
        if m and m.group(1) not in ("veneer", "anon", "page"):
            base = m.group(1).split("+0x")[0]
            shape.append(ins.replace(m.group(0), "<T" + m.group(1)[len(base):] + ">"))
            targets.append(base)
        else:
            shape.append(ins)
    return tuple(shape), targets


def equivalent(a: dict, b: dict) -> set[tuple[str, str]]:
    """The greatest set of pairs whose bodies match once each pair of targets is itself a pair in
    the set, so a call to a copy the linker folded under another name still reads equal."""
    ska = {n: skeleton(x) for n, x in a.items()}
    skb = {n: skeleton(x) for n, x in b.items()}
    by_shape: dict[tuple, list[str]] = {}
    for n, (shape, _) in skb.items():
        by_shape.setdefault(shape, []).append(n)
    pairs = {(x, y) for x, (shape, _) in ska.items() for y in by_shape.get(shape, [])}
    changed = True
    while changed:
        changed = False
        for x, y in list(pairs):
            for tx, ty in zip(ska[x][1], skb[y][1]):
                inside = tx in a and ty in b
                if (inside and (tx, ty) not in pairs) or (not inside and tx != ty):
                    pairs.discard((x, y))
                    changed = True
                    break
    return pairs


def demangled(names: list[str]) -> list[str]:
    if not names:
        return []
    out = subprocess.run(
        ["rustfilt"], input="\n".join(names), capture_output=True, text=True, check=False
    ).stdout
    lines = out.splitlines()
    return lines if len(lines) == len(names) else names


def main() -> int:
    a, b = functions(sys.argv[1]), functions(sys.argv[2])
    play_only = "--play" in sys.argv[3:]
    both = sorted(set(a) & set(b))
    differ = [n for n in both if a[n] != b[n]]
    only_a, only_b = sorted(set(a) - set(b)), sorted(set(b) - set(a))
    print(f"functions: {len(a)} in the first, {len(b)} in the second, {len(both)} in both")
    print(f"identical {len(both) - len(differ)}, differing {len(differ)}")
    print(f"only in the first {len(only_a)}, only in the second {len(only_b)}")
    outside = []
    for title, names in (
        ("differing", differ),
        ("only in the first", only_a),
        ("only in the second", only_b),
    ):
        print(f"--- {title}: {len(names)}")
        for name, text in zip(names, demangled(names)):
            where = "datagen" if DATAGEN.search(name) else "outside"
            if where == "outside":
                outside.append(text)
            size = f"{len(a.get(name, []))}/{len(b.get(name, []))}"
            print(f"  [{where} {size}] {text[:300]}")
            if title == "differing":
                diff = difflib.unified_diff(a[name], b[name], lineterm="", n=0)
                shown = [d for d in diff if d[:1] in "+-" and d[:3] not in ("+++", "---")]
                for d in shown[:6]:
                    print(f"      {d[:160]}")
    if play_only:
        pairs = equivalent(a, b)
        partner_b: dict[str, list[str]] = {}
        for x, y in pairs:
            partner_b.setdefault(x, []).append(y)
        unexplained = []
        print("=== outside datagen's code, read with folded copies matched")
        for name in differ + only_a:
            if DATAGEN.search(name):
                continue
            text = demangled([name])[0]
            if (name, name) in pairs:
                print(f"  same code, a folded target renamed: {text[:200]}")
            elif partner_b.get(name):
                other = demangled(partner_b[name][:1])[0]
                print(f"  same code under another name: {text[:150]} == {other[:150]}")
            else:
                unexplained.append(name)
        for name in only_b:
            if not DATAGEN.search(name) and not any(name in ys for ys in partner_b.values()):
                unexplained.append(name)
        print(f"=== outside datagen's code and not the same code: {len(unexplained)}")
        ska = {n: skeleton(x) for n, x in a.items()}
        skb = {n: skeleton(x) for n, x in b.items()}
        for name in unexplained:
            print(f"  {demangled([name])[0][:300]}")
            for d in list(difflib.unified_diff(a.get(name, []), b.get(name, []), lineterm="", n=1))[:80]:
                print(f"      {d[:160]}")
            if name in ska and name in skb:
                for tx, ty in zip(ska[name][1], skb[name][1]):
                    if tx == ty or (tx, ty) in pairs:
                        continue
                    print(f"    callee pair not matched: {demangled([tx])[0][:120]} / {demangled([ty])[0][:120]}")
                    if tx in a and ty in b:
                        same = ska[tx][0] == skb[ty][0]
                        print(f"      shapes equal: {same}; lengths {len(a[tx])}/{len(b[ty])}")
                        for d in list(difflib.unified_diff(a[tx], b[ty], lineterm="", n=1))[:40]:
                            print(f"        {d[:150]}")
                    else:
                        print(f"      present: first {tx in a}, second {ty in b}")
        return 1 if unexplained else 0
    return 0


if __name__ == "__main__":
    sys.exit(main())
