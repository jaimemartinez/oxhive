#!/bin/bash
# variants.sh SOURCE BUILD OUT NAME=EDIT,EDIT ...   builds QEMU with each group of changes of edits.py,
# always in the same place, and leaves OUT/NAME. NAME= is the source as it comes. With OXHIVE_SYMBOLS=1 they
# keep their symbols, for hotspots.py. OXHIVE_TARGET is what is built, the whole machine if nothing is said.
set -eo pipefail
here=$(dirname "$(readlink -f "$0")")
source=$1 build=$2 out=$3
shift 3
target=${OXHIVE_TARGET:-qemu-system-aarch64}
mkdir -p "$out"
for v; do
    name=${v%%=*} edits=${v#*=}
    if [ -n "$edits" ]; then python3 "$here/edits.py" "$source" "$out/patches-$name" ${edits//,/ } >"$out/$name.log" || { cat "$out/$name.log"; exit 1; }; fi
    ninja -C "$build" "$target" >"$out/$name.build" 2>&1 || { grep -A12 -E 'error:|FAILED' "$out/$name.build"; exit 1; }
    grep -E 'warning:' "$out/$name.build" | sort | uniq -c | sort -rn | head -5 || true
    if [ -n "$OXHIVE_SYMBOLS" ]; then cp "$build/$target" "$out/$name"; else strip -o "$out/$name" "$build/$target"; fi
    if [ -n "$edits" ]; then
        for p in $(printf '%s\n' "$out/patches-$name"/*.patch | sort -r); do patch -s -R -d "$source" -p1 <"$p"; done
    fi
    echo "$name: $(sha256sum <"$out/$name" | cut -c1-16) ${edits:-as it comes}"
done
