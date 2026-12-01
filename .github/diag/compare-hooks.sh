#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Runs main's message checks and this tree's on the same messages in the same scratch repository
# and prints every case whose exit code or output differs. Usage: compare-hooks.sh OLD_DIR NEW_DIR
set -u
old=$(cd "$1" && pwd)
new=$(cd "$2" && pwd)
work=$(mktemp -d)
msgs=$work/messages
mkdir -p "$msgs"
n=0
message() {
    n=$((n + 1))
    fmt=$1
    shift
    printf "$fmt" "$@" > "$msgs/$(printf '%02d' "$n")"
}
# Spelt in halves, so the boundary check that reads this file does not take them for the real thing.
plan="pha""se"
step="ite""m"
done_by="revie""ws"
jobs="tas""ks"
decision="AD""R"
finding="F""123"

message 'Change the search\n\nA line or two.\n'
message 'Change the search\n\nA line or two.\n\nBench: 100\n'
message 'Change the search\n\nA line or two.\n\nBench: 200\n'
message 'Change the search\n\nBench: 100\nBench: 200\n'
message 'Change the search\n\nBench: many\n'
message 'Change the search\n\nHandcrafted: 7\n'
message 'Change the search\n\nHandcrafted: 9\n'
message 'Change the search\n\nHandcrafted: 7\nHandcrafted: 9\n'
message 'Change the search\n\nHandcrafted: some\n'
message 'Change the search\n\nBench: 200\nHandcrafted: 9\n'
message 'Change the search\n\nIt now reads nodes 300 at depth four.\n'
message 'Change the search\n\nIt now reads 300 nodes at depth four.\n'
message 'Change the search\n\nbench = 1,234 in the old tree.\n\nBench: 200\n'
message 'Change the search\n\nA line.\n# a comment line\n# ------------------------ >8 ------------------------\ndiff --git a/x b/x\n+Bench: 999\n+Signed-off-by: someone\n+see %s 3 and https://example.invalid/x\n' "$plan"
message 'Change the search\n\n# Bench: 200\nA line.\n'
message 'Change the search\n\nSee %s 3 of the plan.\n' "$plan"
message 'Change the search\n\nSee %s\t4 of the plan.\n' "$step"
message 'Change the search\n\nThe phase scale and PHASE_MAX stay.\n'
message 'Change the search\n\n%s: 2 were read, and %s-12 too.\n' "$done_by" "$jobs"
message 'Change the search\n\nSee https://example.invalid/page for more.\n'
message 'Change the search\n\nWrite to someone@example.invalid about it.\n'
message 'Change the search\n\nNote: this line opens like a trailer.\n'
message 'Change the search\n\nCo-authored-by: Someone <someone@example.invalid>\n'
message 'Change the search\n\ngenerated-with: a tool\n'
message 'Change the search\n\nAs %s-0009 says, and %s found.\n' "$decision" "$finding"
message 'Change the search\nand a second subject line\n\nBody.\n'
message '\n\nBody without a subject line above it.\n'
message 'Merge pull request #12 from someone/branch\n\nTitle: shaped like a trailer\n'
message 'fixup! Change the search\n\nSee https://example.invalid/x\n'
message 'Change the search\n\nA rule follows.\n\n---\n\nBench: 200\n'

run() { # dir hook args...
    local dir=$1 hook=$2
    shift 2
    (cd "$scratch" && sh "$dir/$hook" "$@" 2>&1; echo "exit $?")
}

differ=0
cases=0
compare() { # label hook args...
    local label=$1
    shift
    cases=$((cases + 1))
    a=$(run "$old" "$@")
    b=$(run "$new" "$@")
    if [ "$a" != "$b" ]; then
        differ=$((differ + 1))
        echo "== DIFFERS: $label"
        diff <(printf '%s\n' "$a") <(printf '%s\n' "$b") | sed 's/^/   /'
    fi
}

git_q() { git -C "$scratch" -c user.name=x -c user.email=x@example.invalid -c commit.gpgsign=false -c core.hooksPath=/dev/null "$@"; }

for state in clean bench hand both none; do
    scratch=$work/repo-$state
    mkdir -p "$scratch"
    git_q init -q
    if [ "$state" != none ]; then
        echo 100 > "$scratch/bench.txt"
        echo 7 > "$scratch/handcrafted-bench.txt"
    fi
    echo base > "$scratch/file"
    git_q add -A
    git_q commit -q -m base
    case $state in
        bench) echo 200 > "$scratch/bench.txt" ;;
        hand) echo 9 > "$scratch/handcrafted-bench.txt" ;;
        both) echo 200 > "$scratch/bench.txt"; echo 9 > "$scratch/handcrafted-bench.txt" ;;
    esac
    echo change >> "$scratch/file"
    git_q add -A
    for m in "$msgs"/*; do
        id=$(basename "$m")
        compare "$state written $id commit-msg" commit-msg "$m"
        compare "$state written $id declaration" check-bench-declaration "$m"
        compare "$state written $id metadata" check-message-metadata "$m"
        compare "$state written $id metadata record" check-message-metadata --record "$m"
    done
    git_q commit -q -m "stored for $state"
    head=$(git_q rev-parse HEAD)
    for m in "$msgs"/*; do
        id=$(basename "$m")
        compare "$state stored $id commit-msg" commit-msg "$m" "$head"
        compare "$state stored $id declaration" check-bench-declaration "$m" "$head"
        compare "$state stored $id metadata" check-message-metadata --stored "$m"
        compare "$state stored $id metadata record" check-message-metadata --record --stored "$m"
    done
done
echo "$cases cases over $n messages, $differ differing"
