#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Checks that every unsafe block, function, impl, trait, extern block and attribute in the tracked
# Rust files is in the unsafe crate, and prints any that is not. Usage: check-unsafe.sh ROOT, which
# must be a git work tree.
set -eu
cd "$1"
token='(^|[^A-Za-z0-9_])unsafe[[:space:]]*(\{|\(|(fn|impl|trait|extern)([^A-Za-z0-9_]|$))'
found=$(git ls-files -z -- '*.rs' ':(exclude)unsafe/' | xargs -0 grep -nHE "$token" || true)
if [ -n "$found" ]; then
  echo "$found"
  echo "::error::unsafe outside the unsafe crate"
  exit 1
fi
inside=$(git ls-files -z -- 'unsafe/*.rs' | xargs -0 grep -chE "$token" | awk '{n += $1} END {print n + 0}')
echo "no unsafe outside the unsafe crate; $inside line(s) inside it"
