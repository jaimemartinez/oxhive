#!/bin/bash
# Own
# right.sh OURS [THEIRS]: the programs of this folder give the same by themselves (or with THEIRS, for another architecture, whose compiler is CC) and with OURS (the program with the architecture, if it needs it). Ends with 1 if one does not.
set -u
here=$(cd "$(dirname "$0")" && pwd) ours=$1 theirs=${2:-} bad=0
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
same() {
	local name=$1 a b; shift
	# shellcheck disable=SC2086
	${own:-$theirs "$@"} >"$work/n" 2>"$work/ne"; a=$?
	# shellcheck disable=SC2086
	timeout 60 $ours "$@" >"$work/o" 2>"$work/oe"; b=$?
	if [ $a = $b ] && cmp -s "$work/n" "$work/o"; then echo "ok $name"; grep -h " ms$" "$work/ne" "$work/oe"; return 0; fi
	bad=1; echo "FAIL $name: ended with $b and not $a; $(diff "$work/n" "$work/o" | grep -c '^>') lines are others"
	diff "$work/n" "$work/o" | head -"${LINES_:-20}"; head -c 600 "$work/oe"
	# shellcheck disable=SC2086
	OXHIVE_COUNTS=1 timeout 60 $ours "$@" 2>&1 >/dev/null | grep -a "not known" | sort | uniq -c | head -5; return 1
}
${CC:-gcc} -nostdlib -static -o "$work/bare" "$here/bare.S" 2>/dev/null && same bare "$work/bare"
${CC:-gcc} -O2 -static -o "$work/hello" "$here/hello.c" -lm && same hello "$work/hello" x
${CC:-gcc} -O2 -static -pthread -o "$work/system" "$here/system.c" && same system "$work/system"
# QEMU 8.2.2 fails in some of this one: what it has to give is what this machine gives by itself.
gcc -O1 -w -static -pthread ${theirs:+-DSAME} -o "$work/own" "$here/maps.c" && ${CC:-gcc} -O1 -w -static -pthread -o "$work/maps" "$here/maps.c" && own="$work/own" same maps "$work/maps"
all="x86 x86-long forms" how="-msse4.1 -mpopcnt"
[ -z "$theirs" ] || { all=arm64; how="-march=armv8.1-a+crc+crypto+dotprod"; }
for each in $all; do
# shellcheck disable=SC2086
if ${CC:-gcc} -O1 $how -static -o "$work/each" "$here/$each.c" && ! same $each "$work/each"; then
	k=0
	# The names that differ; a name of several lines has ^ between them.
	for one in $(python3 -c '
import re, sys
a, b = (re.findall(r"(?ms)(.*?) *\b([0-9a-f]{16})$\n?", open(f).read()) for f in sys.argv[1:])
print(*(n.strip().replace(" ", "~").replace("\n", "^") for (n, x), (_, y) in zip(a, b) if x != y))' "$work/n" "$work/o"); do
		one=${one//\~/ }; one=${one//^/$'\n'}
		k=$((k + 1)); echo "--- $one"
		[ $k -gt "${ONES:-60}" ] && continue
		# shellcheck disable=SC2086
		$theirs "$work/each" "$one" >"$work/n1"
		# shellcheck disable=SC2086
		timeout 60 $ours "$work/each" "$one" >"$work/o1" 2>&1; python3 -c '
import sys
a, b = (open(f, errors="replace").read().splitlines() for f in sys.argv[1:3])
left, given, n = int(sys.argv[3]), "", 0
if len(a) != len(b): print("not as many lines:", len(a), len(b), *b[-2:])
for x, y in zip(a, b):
    if x and x[0] != " ": given, n = x, 0
    n += 1
    if x != y and left:
        if given: print(given)
        print("   the", n - 1, "has to be", x.strip(), "and is", y.strip()); given = ""; left -= 1
' "$work/n1" "$work/o1" "${SHOWN:-4}"
	done
fi
done
exit $bad
