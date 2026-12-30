#!/usr/bin/env bash
# What it costs to have the system on a mirror, also when the mirror has only one half (docs/ISO.md). Drives of memory, which
# take almost no time, so what is seen is the cost of the layer itself and not of a drive: with a real one it is less.
# Needs fio, mdadm and root. Only for a computer that is thrown away after: it takes its drives of memory.
set -euo pipefail
[ "$(id -u)" = 0 ] && [ "${1:-}" = --throwaway ] || { echo "only as root, with --throwaway, in a computer that is thrown away after" >&2; exit 2; }
modprobe brd rd_nr=3 rd_size=$((768 * 1024))
modprobe raid1
md=/dev/md77
# Not a millisecond of the memory of the system in between.
one() {
    fio --name=x --filename="$1" --direct=1 --ioengine=libaio --time_based --runtime=8 --ramp_time=1 --size=700M --output-format=json "${@:2}" |
        python3 -c 'import json, sys
j = json.load(sys.stdin)["jobs"]
w = "write" if j[0]["write"]["iops"] else "read"
n, k = sum(x[w]["iops"] for x in j), sum(x[w]["bw_bytes"] for x in j)
t = max(x[w]["clat_ns"]["percentile"]["99.000000"] for x in j)
print(f"{n:>10.0f}/s {k / 1e6:>8.0f} MB/s {1e6 / n * len(j):>8.1f} us each, 99% in {t / 1000:.0f} us")'
}
row() {
    echo "== $1"
    printf '%-28s' "write 4K, one at a time"; one "$2" --rw=randwrite --bs=4k --iodepth=1
    printf '%-28s' "read 4K, one at a time"; one "$2" --rw=randread --bs=4k --iodepth=1
    printf '%-28s' "write 4K, 4 with 32 each"; one "$2" --rw=randwrite --bs=4k --iodepth=32 --numjobs=4
    printf '%-28s' "read 4K, 4 with 32 each"; one "$2" --rw=randread --bs=4k --iodepth=32 --numjobs=4
    printf '%-28s' "write 1M in a row"; one "$2" --rw=write --bs=1M --iodepth=4
}
row "a drive without anything" /dev/ram0
mdadm --quiet --create $md --run --level=1 --raid-devices=1 --force --metadata=1.2 --bitmap=none /dev/ram0
row "a mirror with one half" $md
# As the node does when the second drive is added.
mdadm --quiet --grow $md --bitmap=internal
mdadm --quiet $md --add /dev/ram1
mdadm --quiet --grow $md --raid-devices=2
udevadm settle || true
mdadm --wait $md || true
cat /proc/mdstat
row "a mirror with two halves" $md
mdadm --quiet --stop $md
