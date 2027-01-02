#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Usage, in the directory that holds the binaries: check-avx512-ran.sh FILE_FOR_THE_NAMES_NOT_RUN
set -euo pipefail
api="repos/$GITHUB_REPOSITORY/actions"
runs=
[ "$PLAIN" = all ] || runs=$(gh api "$api/workflows/release.yml/runs?head_sha=$COMMIT&per_page=100" --jq '.workflow_runs[].id')
steps='.jobs[] | . as $job | .steps[]? | select(.name | startswith("Check the built file"))
  | [$job.name, $job.run_attempt, .conclusion // (if $job.status == "completed" then "lost" else "running" end),
    (.name | ltrimstr("Check the built file on"))] | @tsv'
failed=0
for run in $(printf '%s\n' "$GITHUB_RUN_ID" $runs | sort -u); do
  list=$(gh api "$api/runs/$run/jobs?filter=all&per_page=100" --paginate --jq "$steps")
  [ -n "$list" ] || [ "$run" != "$GITHUB_RUN_ID" ] \
    || { echo "::error::GitHub names no check of an AVX-512 binary in this run"; exit 1; }
  # A machine without AVX-512 skips the step and the job is green. So only a pass clears a failure,
  # and only on the same processor, because a fault may show on one kind alone.
  bad=$(sort -t $'\t' -k 1,1 -k 2,2n <<< "$list" | awk -F '\t' -v plain="$PLAIN" '
    $3 == "success" && plain == "none" && $4 !~ /^ *$|[$]/ { delete bad[$1 "," $4] }
    $3 ~ /failure|cancelled|timed_out|lost/ { bad[$1 "," $4] = $2 }
    END { for (job in bad) print job ", attempt " bad[job] }')
  [ -z "$bad" ] || { echo "::error::run $run: an AVX-512 binary failed its checks"; echo "$bad"; failed=1; }
done
: > "$1"
for file in cadence-*-avx512*; do
  sum=$(sha256sum "$file" | cut -d' ' -f1)
  n=$(cat checked/*.txt 2> /dev/null | grep -c "^$sum " || true)
  if [ "$n" -gt 0 ]; then
    echo "$file: this very file passed its checks on $n machines with AVX-512"
  elif [ "$PLAIN" != none ] && [ ! -e "profiles/$file.profdata" ]; then
    echo "::notice::$file has no recorded profile, and no machine with AVX-512 has run it"
    echo "$file" >> "$1"
  else
    echo "::error::no machine with AVX-512 has run $file: run one of its jobs again until one has"
    failed=1
  fi
done
exit "$failed"
