#!/bin/bash
# Own
# Where each program puts the bitmaps of an image, after each order: tests/bitmap-places.sh OURS THEIRS. For test 190.
# The only difference has to be that the original writes again a bitmap that did not change, in another cluster, and leaves the one of before as a hole.
set -eu
ours=$(realpath "$1") theirs=$(realpath "$2") see=$(realpath "$(dirname "$0")/bitmap-places.py")
D=$(mktemp -d); trap 'rm -rf "$D"' EXIT; cd "$D"
for who in ours theirs; do
  "${!who}" create -q -f qcow2 -o cluster_size=2M $who 2T
  python3 -I "$see" $who >$who.0
  "${!who}" bitmap --add --granularity 512 -f qcow2 $who b1
  python3 -I "$see" $who >$who.1
  "${!who}" bitmap --add -g 2M -f qcow2 $who b2
  python3 -I "$see" $who >$who.2
  for with in ours theirs; do "${!with}" check -q -f qcow2 $who || { echo "WRONG: $with finds something in what $who made"; exit 1; }; done
  for with in ours theirs; do "${!with}" info --output=json -f qcow2 $who | python3 -I -c 'import json, sys; print(json.load(sys.stdin)["format-specific"]["data"]["bitmaps"])'; done >$who.info
done
for n in 0 1 2; do echo "== after order $n: ours, and then theirs"; cat ours.$n; echo; cat theirs.$n; done
[ "$(sort -u ours.info theirs.info | wc -l)" = 1 ] || { echo "WRONG: the bitmaps are not the same"; cat ours.info theirs.info; exit 1; }
"$theirs" compare -q -f qcow2 -F qcow2 ours theirs || { echo "WRONG: the disks are not the same"; exit 1; }
cmp ours.0 theirs.0; cmp ours.1 theirs.1
python3 -I - ours.2 theirs.2 <<'P'
import sys
a, b = ([l.split(" ", 1) for l in open(n).read().splitlines()] for n in sys.argv[1:])
free = [k for k, what in b if what.startswith("free") and k not in [k for k, what in a if what.startswith("free")]]
what = lambda all_: sorted(w for _, w in all_ if not w.startswith("free"))
assert what(a) == what(b), "what is in the clusters is not the same"
assert not [k for k, w in a if w.startswith("free") and [k, w] not in b], "ours left a hole where the original has none"
print(f"ours has {len(a)} clusters and the original {len(b)}: the same things in both, and {len(free)} that is free only in the original")
assert len(free) == len(b) - len(a) == 1, "it is not only one cluster"
P
