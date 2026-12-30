#!/bin/bash
# fuzz-all.sh PART PARTS SECONDS: fuzz.sh with one of every PARTS devices, so many seconds each one. All are tried though one fails, and it says at the end which ones did.
set -uo pipefail
HERE=$(dirname "$0")
ALL=$("$HERE/fuzz.sh" list 0 | sed -n 's/^device //p' | sort)
[ -n "$ALL" ] || { echo "there are no devices"; exit 1; }
BAD=
N=0
for d in $ALL; do
    N=$((N + 1))
    [ $((N % $2)) = "$1" ] || continue
    echo "== $d"
    if ! "$HERE/fuzz.sh" "$d" "$3" > "/tmp/fuzz-$d.log" 2>&1; then
        BAD="$BAD $d"
        grep -aE -A6 'panicked|ERROR|SUMMARY' "/tmp/fuzz-$d.log" | head -40
        # The bytes, to write its trial.
        for f in "$HERE"/fuzz/artifacts/*; do [ -f "$f" ] && { echo "$d: $f"; xxd -p "$f" | head -40; rm "$f"; }; done
    fi
    grep -aE '^(Done|#[0-9]+.*DONE)' "/tmp/fuzz-$d.log" | tail -2
done
[ -z "$BAD" ] || { echo "WITH FAULTS:$BAD"; exit 1; }
