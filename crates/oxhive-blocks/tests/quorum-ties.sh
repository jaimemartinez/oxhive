#!/bin/bash
# quorum-ties.sh OURS THEIRS: what a read of `quorum` gives when as many children say one thing as another, by the exerciser of ours and by that of the
# original, and what is left in each child, with and without `rewrite-corrupted`.
#
# It ends with 1 if ours gives anything in a tie or changes a child, or if the original does not do what docs/BLOCKS.md says of it.
set -uo pipefail
ours=$(realpath "$1") theirs=$(realpath "$2")
d=$(mktemp -d) && cd "$d" || exit 2
trap 'rm -rf "$d"' EXIT
bad=0
wrong() { echo "WRONG: $*"; bad=1; }

# try PROGRAM THRESHOLD REWRITE BYTES...: one child for each byte, full of it.
try() {
  local program=$1 threshold=$2 rewrite=$3 n=0 how="driver=quorum,vote-threshold=$2,rewrite-corrupted=$3" b
  shift 3
  for b in "$@"; do
    head -c 65536 /dev/zero | tr '\0' "$b" >"c$n"
    how+=",children.$n.driver=raw,children.$n.file.filename=c$n"
    n=$((n + 1))
  done
  said=$("$program" --image-opts -c 'read -v 0 16' "$how" 2>&1)
  code=$?
  got=$(grep -oE '^0+: ( ?[0-9a-f]{2}){1}' <<<"$said" | head -1 | tail -c 3)
  [ -n "$got" ] && got=$(printf "\\x$got") || got=nothing
  # What the first and the last byte of each one are now.
  left=$(for ((i = 0; i < n; i++)); do head -c 1 "c$i"; tail -c 1 "c$i"; printf ' '; done)
}

for rewrite in off on; do
  for tie in "1 A B" "1 B A" "2 A A B B" "2 B B A A" "2 A B A B" "1 A B C" "2 A A B B C"; do
    read -r threshold all <<<"$tie"
    was=$(for b in $all; do printf '%s ' "$b$b"; done)
    for who in ours theirs; do
      # shellcheck disable=SC2086
      try "${!who}" "$threshold" "$rewrite" $all
      echo "$who, children $all, threshold $threshold, rewrite $rewrite: gives $got, ends with $code, left $left$(grep -oE 'read failed.*' <<<"$said")"
      if [ $who = ours ]; then
        [ "$got" = nothing ] || wrong "ours gave one of the two"
        [ "$left" = "$was" ] || wrong "ours changed a child"
        # What a person does then: the line says who is on each side, and each one opens alone.
        grep -qE '^quorum: offset=0 bytes=16 .*: children\.0.* against children\.' <<<"$said" || wrong "ours does not say who is on each side"
        i=0
        for b in $all; do
          "$ours" -r -f raw -c "read -P 0x$(printf '%x' "'$b") 0 64k" "c$i" >/dev/null 2>&1 || wrong "child $i does not open alone with what it had"
          i=$((i + 1))
        done
      else
        [ "$got" != nothing ] || wrong "the original gives nothing either, so this is no difference"
      fi
    done
  done
done
# And where there is no tie, both do the same.
for rewrite in off on; do
  for vote in "2 A A B" "2 B A A" "1 A A B" "3 A A B" "2 A B"; do
    read -r threshold all <<<"$vote"
    # shellcheck disable=SC2086
    try "$ours" "$threshold" "$rewrite" $all
    a="$got $code $left"
    # shellcheck disable=SC2086
    try "$theirs" "$threshold" "$rewrite" $all
    echo "no tie, children $all, threshold $threshold, rewrite $rewrite: ours $a, theirs $got $code $left"
    [ "$a" = "$got $code $left" ] || wrong "not the same without a tie"
  done
done
exit $bad
