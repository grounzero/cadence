#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Usage: test-release-binary.sh tests BINARY every|started   started: SLOW_TESTS and what starts it
#        test-release-binary.sh stress SECONDS [BINARY]      without BINARY, the test build
set -euo pipefail
path() { if [ "$RUNNER_OS" = Windows ]; then cygpath -w "${1%.exe}.exe"; else echo "$1"; fi; }
case "$1" in
tests)
  CADENCE_BIN=$(path "$2")
  export CADENCE_BIN
  # All three read lines that only a test build prints.
  skips=(--skip go::every_search_thread_is_given_the_primary_s_limits_and_tunables
    --skip every_thread_s_histories_come_back_for_the_next_go
    --skip go::one_thread_s_search_is_given_what_a_group_s_primary_is)
  targets=()
  [ "$3" != every ] || targets=(--lib --bins)
  for f in engine/tests/*.rs; do
    n=$(basename "$f" .rs)
    # This file needs a build that lists the tunables, and ci.yml runs it against one.
    [ "$n" != tune ] || continue
    # A test file split into parts keeps them in a directory of its own name.
    if [ "$3" = every ] \
      || grep -qsE 'binary\(\)|talk(_bytes)?\(|Engine::|Command::new' "$f" "engine/tests/$n"/*.rs \
      || case " ${SLOW_TESTS:-} " in *" $n "*) true ;; *) false ;; esac; then
      targets+=(--test "$n")
    fi
  done
  echo "release-binary pass: ${targets[*]}"
  listed=$(cargo test --locked -p cadence-engine "${targets[@]}" ${CONFIG_ARG:-} -- --list 2> /dev/null | grep -c ': test$')
  status=0
  cargo test --locked -p cadence-engine "${targets[@]}" ${CONFIG_ARG:-} -- --exact "${skips[@]}" 2>&1 \
    | tee release-uci.log || status=$?
  read -r passed ignored skipped < <(grep -h '^test result:' release-uci.log \
    | awk '{p += $4; i += $8; s += $12} END {print p + 0, i + 0, s + 0}')
  echo "### Engine tests on the release binary" >> "$GITHUB_STEP_SUMMARY"
  echo "$passed passed, $ignored ignored, $skipped skipped, of $listed" >> "$GITHUB_STEP_SUMMARY"
  [ "$status" -eq 0 ] || exit "$status"
  [ "$skipped" -eq 3 ] || { echo "::error::the skips matched $skipped tests and not three"; exit 1; }
  [ $((passed + ignored + skipped)) -eq "$listed" ] \
    || { echo "::error::$passed passed, $ignored ignored and $skipped skipped of $listed"; exit 1; }
  ;;
stress)
  export CADENCE_STRESS_SECS=$2
  build=test
  unset CADENCE_BIN
  if [ -n "${3:-}" ]; then
    build=release
    CADENCE_BIN=$(path "$3")
    export CADENCE_BIN
  fi
  status=0
  cargo test --locked -p cadence-engine --test uci_stream ${CONFIG_ARG:-} \
    -- --ignored --test-threads 1 --nocapture 2>&1 | tee "stress-$build.log" || status=$?
  grep -h -e ' streams, ' -e '^test result:' "stress-$build.log" \
    | sed "s/^/$build build: /" >> "$GITHUB_STEP_SUMMARY" || true
  [ "$status" -eq 0 ] || exit "$status"
  grep -q '^test result: ok\. 2 passed; 0 failed; 0 ignored' "stress-$build.log" \
    || { echo "::error::the $build build's stress run did not pass both thread counts"; exit 1; }
  ;;
*)
  echo "::error::test-release-binary.sh: neither tests nor stress"
  exit 1
  ;;
esac
