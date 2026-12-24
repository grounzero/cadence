#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Checks the options a binary lists in answer to `uci`, and their order: the fourteen a release has,
# then in a tune's build the parameters that its `cadence spsa` prints. Usage: check-uci-options.sh
# BINARY [tune]
set -eu
bin=$1
want='UCI_Chess960
Hash
Threads
MultiPV
UCI_LimitStrength
UCI_Elo
Ponder
Move Overhead
Clear Hash
Use NNUE
EvalFile
SyzygyPath
SyzygyProbeLimit
UCI_EngineAbout'
if [ "${2:-}" = tune ]; then
    want=$(printf '%s\n%s' "$want" "$("$bin" spsa | tr -d '\r' | cut -d, -f1)")
fi
got=$(printf 'uci\nquit\n' | "$bin" | tr -d '\r' \
    | sed -n -E 's/^option name (.+) type (check|spin|combo|button|string)( .*)?$/\1/p')
if [ "$got" != "$want" ]; then
    echo "::error::$bin lists other options than expected"
    diff <(printf '%s\n' "$want") <(printf '%s\n' "$got") || true
    exit 1
fi
echo "$bin lists $(printf '%s\n' "$got" | wc -l | tr -d ' ') options, as expected"
