#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Usage: check-release-binary.sh BINARY VERSION
set -euo pipefail
bin=$1
out=$(printf 'uci\nisready\nquit\n' | "$bin" | tr -d '\r')
echo "$out"
grep -Fqx "id name Cadence $2" <<< "$out" \
  || { echo "::error::the binary does not call itself Cadence $2"; exit 1; }
grep -qx 'uciok' <<< "$out" || { echo "::error::no uciok"; exit 1; }
grep -qx 'readyok' <<< "$out" || { echo "::error::no readyok"; exit 1; }
bash .github/check-uci-options.sh "$bin"
grep -qx 'TUNE := 0' Makefile || { echo "::error::the tagged Makefile holds a tune's switch"; exit 1; }
last=$("$bin" bench | tail -n 1 | tr -d '\r')
echo "$last"
expected=$(tr -d '[:space:]' < bench.txt)
[ "${last%% *}" = "$expected" ] \
  || { echo "::error::cadence bench is ${last%% *} nodes but bench.txt says $expected"; exit 1; }
echo "$last" >> "$GITHUB_STEP_SUMMARY"
