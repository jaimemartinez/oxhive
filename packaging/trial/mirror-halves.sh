#!/usr/bin/env bash
# What the usual tools do with the two halves of a mirror that are not the same, which is why the node chooses by itself
# (docs/ISO.md). It says what it sees, and is no test of Oxhive. Needs mdadm and root. Only for a computer
# that is thrown away after.
set -euo pipefail
[ "$(id -u)" = 0 ] && [ "${1:-}" = --throwaway ] || { echo "only as root, with --throwaway, in a computer that is thrown away after" >&2; exit 2; }
work=$(mktemp -d /var/tmp/halves.XXXXXX)
cd "$work"
modprobe raid1
md=/dev/md78
# Only what is asked for here puts anything together.
mkdir -p /etc/mdadm
echo 'AUTO -all' >/etc/mdadm/mdadm.conf
trap 'mdadm -q --stop $md || true; losetup -D; rm -rf "$work"' EXIT
make() {
    mdadm -q --stop $md 2>/dev/null || true
    losetup -D
    rm -f a b
    truncate -s 300M a b
    A=$(losetup -f --show a) B=$(losetup -f --show b)
    mdadm -q --create $md --run --level=1 --raid-devices=2 --metadata=1.2 --bitmap=internal --assume-clean "$A" "$B"
    dd if=/dev/zero of=$md bs=1M status=none 2>/dev/null || true
    sync
    # The bitmap is empty again after a while.
    sleep 12
    mdadm -q --stop $md
}
word() { printf '%-12s' "$1" | dd of=$md bs=4096 seek="$2" conv=notrunc,sync oflag=direct status=none; }
read_() { dd if="$1" bs=4096 skip="$2" count=1 iflag=direct status=none | tr -d '\0' | xargs; }
at() { mdadm --examine "$1" | sed -n 's/^ *Data Offset : \([0-9]*\) sectors/\1/p'; }
alone() { mdadm -q --assemble --run $md "$1" >/dev/null 2>&1; }

for order in "A B" "B A"; do
    echo "== both halves were used apart, and come back in the order $order, one by one as udev does"
    make
    alone "$A"; word only-in-A 100; word A-was-here 200; sleep 1; mdadm -q --stop $md
    alone "$B"; word only-in-B 300; sleep 1; mdadm -q --stop $md
    for x in $order; do echo "  mdadm --incremental ${x}: $(mdadm --incremental --config=/dev/null "${!x}" 2>&1 | head -2 | xargs)"; done
    now=$(sed -n 's/^\(md[^ ]*\) : .*/\1/p' /proc/mdstat | head -1)
    sleep 5
    sed 's/^/  | /' /proc/mdstat
    o=$(at "$A")
    for n in 100 200 300; do echo "  place $n: A has '$(read_ "$A" $((o / 8 + n)))', B has '$(read_ "$B" $((o / 8 + n)))'"; done
    [ -z "$now" ] || mdadm -q --stop "/dev/$now" || true
done
echo "== the same, with mdadm --assemble"
make
alone "$A"; word only-in-A 100; sleep 1; mdadm -q --stop $md
alone "$B"; word only-in-B 300; sleep 1; mdadm -q --stop $md
mdadm --assemble --run $md "$A" "$B" 2>&1 | sed 's/^/  /' || true
mdadm -q --stop $md || true
