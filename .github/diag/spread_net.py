#!/usr/bin/env python3
"""Widen a mirrored net and spread it over N king buckets, so it scores every position as the one read.

Reads a net of the mirrored layout (768 rows) and writes either the mirrored layout at a wider width
(--buckets 0) or the bucketed layout (N x 768 rows, each bucket a copy) at that width. The added
lanes are zero, so a fixed-depth search plays the same tree at the wider and bucketed layout's cost.

    python3 -I spread_net.py IN OUT --width 768 --buckets 4
"""
import struct
import sys

HEADER, ROWS = 128, 768
INPUTS_AT, WIDTH_AT, LAYOUT_AT = 6, 8, 18
MIRRORED, BUCKETED = 1, 2


def main(argv):
    width, buckets = 768, 4
    args = list(argv[1:])
    for flag in ("--width", "--buckets"):
        if flag in args:
            at = args.index(flag)
            value = int(args[at + 1])
            del args[at:at + 2]
            if flag == "--width":
                width = value
            else:
                buckets = value
    src, dst = args
    data = open(src, "rb").read()
    header, payload = bytearray(data[:HEADER]), data[HEADER:]
    (inputs,) = struct.unpack_from("<H", header, INPUTS_AT)
    (hidden,) = struct.unpack_from("<H", header, WIDTH_AT)
    if inputs != ROWS or header[LAYOUT_AT] != MIRRORED:
        sys.exit(f"DID NOT RUN: {src} is not a mirrored net of {ROWS} rows")
    if len(payload) != 2 * (ROWS * hidden + hidden + 2 * hidden + 1) or width < hidden:
        sys.exit(f"DID NOT RUN: {src} has {len(payload)} bytes of weights at width {hidden}")
    row = 2 * hidden
    pad = bytes(2 * (width - hidden))
    rows = [payload[i * row:(i + 1) * row] + pad for i in range(ROWS + 3)]
    features, rest = rows[:ROWS], rows[ROWS:]
    copies = max(buckets, 1)
    struct.pack_into("<H", header, INPUTS_AT, copies * ROWS)
    struct.pack_into("<H", header, WIDTH_AT, width)
    header[LAYOUT_AT] = BUCKETED if buckets else MIRRORED
    out = bytes(header) + b"".join(features) * copies + b"".join(rest) + payload[(ROWS + 3) * row:]
    want = HEADER + 2 * (copies * ROWS * width + width + 2 * width + 1)
    if len(out) != want:
        sys.exit(f"DID NOT RUN: wrote {len(out)} bytes, want {want}")
    open(dst, "wb").write(out)
    print(f"{dst}: {len(out)} bytes, {copies * ROWS} rows at width {width}, from {src} at {hidden}")


if __name__ == "__main__":
    main(sys.argv)
