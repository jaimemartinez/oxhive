#!/bin/bash
# Ours beside qemu-user, by turns, on this machine: nanoseconds of each loop of two or three operations.   speed.sh WORK ROUNDS
set -euo pipefail
work=$1 rounds=$2
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$work"
aarch64-linux-gnu-gcc -O2 -static -frounding-math -ffp-contract=off -fno-math-errno -o "$work/arm64" "$here/speed.c" -lm
powerpc64le-linux-gnu-gcc -O2 -static -frounding-math -ffp-contract=off -fno-math-errno -mcpu=power9 -mfloat128 -mfloat128-hardware -DQUAD=__float128 -o "$work/power" "$here/speed.c" -lm
gcc -O2 -static -o "$work/curves" "$here/speed.c" -lm
rm -f "$work"/speed-*
for _ in $(seq "$rounds"); do
    "$SPEED" >> "$work/speed-ours"
    qemu-aarch64 "$work/arm64" >> "$work/speed-qemu-arm64"
    "$work/curves" >> "$work/speed-processor"
    qemu-x86_64 "$work/curves" >> "$work/speed-qemu-x86_64"
    qemu-ppc64le -cpu power9 "$work/power" >> "$work/speed-qemu-power"
done
python3 - "$work" <<'P'
import collections, statistics, sys
def read(name):
    out = collections.defaultdict(list)
    for line in open(f"{sys.argv[1]}/speed-{name}"):
        what, ns = line.split()
        out[what].append(float(ns))
    return out
ours, arm, power, intel, node = read("ours"), read("qemu-arm64"), read("qemu-power"), read("qemu-x86_64"), read("processor")
def show(all, what, bits):
    if what not in all:
        return f"{'-':>24}"
    empty = statistics.median(all[f"empty{bits}"]) if f"empty{bits}" in all else 0
    some = [n - empty for n in all[what]]
    return f"{statistics.median(some):8.2f} ({min(some):.2f} to {max(some):.2f})".rjust(24)
print(f"{'':14}{'ours':>24}{'qemu-aarch64':>24}{'qemu-ppc64le':>24}{'qemu-x86_64':>24}{'this processor':>24}   (the empty loop is taken away from those of qemu)")
for what in ours:
    bits = what.lstrip("abcdefghijklmnopqrstuvwxyz")
    print(f"{what:14}{show(ours, what, bits)}{show(arm, what, bits)}{show(power, what, bits)}{show(intel, what, bits)}{show(node, what, bits)}")
P
