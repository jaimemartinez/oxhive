#!/bin/sh
# pieces.sh SOURCE   prints what pieces.txt asks for, and says whether each patch of patches/ still fits.
here=$(dirname "$(readlink -f "$0")")
cd "$1" || exit 1
grep -v '^#' "$here/pieces.txt" | while read -r file what; do
    printf '\n===== %s %s\n' "$file" "$what"
    [ -f "$file" ] || { echo "is not there"; continue; }
    if [ -z "$what" ]; then cat -n "$file"; continue; fi
    # A declaration ends in its own line, a definition of the preprocessor in the first without \.
    WHAT=$what awk 'BEGIN { w = ENVIRON["WHAT"] }
        !on && $0 ~ w { on = 1; pre = /^#/; body = 0; from = NR }
        on { printf "%6d  %s\n", NR, $0; n++ }
        on && /\{/ { body = 1 }
        on && pre && !/\\$/ { on = 0; next }
        on && !pre && (/^}/ || (!body && /;[ \t]*$/) || (from == NR && /^TRANS.*\)$/)) { on = 0; print "" }
        END { if (!n) print "nothing found" }' "$file"
done
for p in "$here"/patches/*.patch; do
    [ -f "$p" ] || continue
    printf '\n===== %s\n' "$(basename "$p")"
    # One after the other, in a copy that is thrown away with the runner.
    if patch -p1 --dry-run --force <"$p"; then patch -p1 --force -s <"$p"; else bad=1; patch -p1 --force -r - --verbose --dry-run <"$p"; fi
done
exit ${bad:-0}
