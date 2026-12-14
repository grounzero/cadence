#!/usr/bin/env python3
"""A scratch reading, never merged: two release binaries compared function by function after
objdump, with every address and layout-dependent offset taken out, so a function whose code did not
change reads equal wherever the linker placed it. With `--play`, every function whose name holds a
copy of the search other than play's is set aside as datagen's, which needs v0 symbol names."""

import re
import subprocess
import sys

HEADER = re.compile(r"^[0-9a-f]+ <(.+)>:$")
LINE = re.compile(r"^\s*[0-9a-f]+:\s+(.*)$")
RIP = re.compile(r"-?0x[0-9a-f]+\(%rip\)")
TARGET = re.compile(r"\b[0-9a-f]+ <")
ANON = re.compile(r"<anon\.[0-9a-f]+\.[0-9]+(\+0x[0-9a-f]+)?>")
ADRP = re.compile(r"^adrp\s+(x[0-9]+),")
LOW = re.compile(r"^(add|ldr[a-z]*|str[a-z]*)\s+.*\[?(x[0-9]+), #(0x[0-9a-f]+|[0-9]+)\]?")
DATAGEN = re.compile(r"Datagen|datagen")


def normalise(text: str, pages: set[str]) -> str:
    text = text.split("//")[0].rstrip()
    text = RIP.sub("(%rip)", text)
    text = TARGET.sub("<", text)
    text = ANON.sub("<anon>", text)
    m = ADRP.match(text)
    if m:
        pages.add(m.group(1))
        return f"adrp {m.group(1)}, <page>"
    m = LOW.match(text)
    if m and m.group(2) in pages:
        text = text.replace(f"#{m.group(3)}", "#lo12")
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
            while name in found:
                name += "'"
            continue
        m = LINE.match(line)
        if name is not None and m:
            body.append(normalise(m.group(1), pages))
    if name is not None:
        found[name] = body
    return found


def demangled(names: list[str]) -> list[str]:
    if not names:
        return []
    out = subprocess.run(
        ["c++filt"], input="\n".join(names), capture_output=True, text=True, check=False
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
    for title, names in (
        ("differing", differ),
        ("only in the first", only_a),
        ("only in the second", only_b),
    ):
        shown = demangled(names)
        print(f"--- {title}: {len(names)}")
        for name, text in zip(names, shown):
            size = f"{len(a.get(name, []))}/{len(b.get(name, []))}"
            print(f"  [{size}] {text[:400]}")
    if play_only:
        named = demangled(differ + only_a + only_b)
        outside = [t for t in named if not DATAGEN.search(t)]
        print(f"=== changed or added outside datagen's code: {len(outside)}")
        for text in outside:
            print(f"  {text[:400]}")
        return 1 if outside else 0
    return 0


if __name__ == "__main__":
    sys.exit(main())
