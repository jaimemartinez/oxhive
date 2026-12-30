#!/bin/bash
# A device of the kernel over our program: root, the module nbd, and qemu-img of the system.
# nbd-kernel.sh NBD WORK, where NBD is our program.
set -u
nbd=$1 work=$2 bad=0
mkdir -p "$work" && cd "$work" || exit 1
[ -b /dev/nbd0 ] || { echo "there is no /dev/nbd0"; exit 1; }
is() { # name, then what has to go well
    local name=$1; shift
    if "$@" >step.log 2>&1; then echo "as it should: $name"; else bad=$((bad + 1)); echo "##### $name"; tail -20 step.log; fi
}
not() { ! "$@"; }
free() { for _ in $(seq 200); do [ -e /sys/block/nbd0/pid ] || [ -n "$(pgrep -f "$nbd -c")" ] || return 0; sleep 0.05; done; return 1; }
sizes() { [ "$(blockdev --getsize64 /dev/nbd0)" = "$1" ] && [ "$(blockdev --getss /dev/nbd0)" = 512 ]; }

qemu-img create -q -f qcow2 a.qcow2 200M
is "given" "$nbd" -c /dev/nbd0 --discard=unmap -f qcow2 a.qcow2
is "it can be used at once" sizes $((200 << 20))
is "somebody else does not take it" not "$nbd" -c /dev/nbd0 -k "$work/other" -f qcow2 --read-only a.qcow2
is "and it goes on" sizes $((200 << 20))
is "a file system" mkfs.ext4 -q /dev/nbd0
mkdir -p m
is "mounted" mount /dev/nbd0 m
mountpoint -q m || exit 1
dd if=/dev/urandom of=data bs=1M count=60 status=none
is "written" cp data m/data
is "with fsync" dd if=data of=m/more bs=64k count=100 conv=fsync
is "flushed" sync -f m
is "discarded" bash -c 'rm m/more && fstrim -v m'
is "let go" umount m
is "disconnected" "$nbd" -d /dev/nbd0
is "the program ends" free
is "nothing is wrong in the image" qemu-img check a.qcow2
is "given again to be read" "$nbd" -r -c /dev/nbd0 -f qcow2 a.qcow2
is "it is only to be read" not dd if=data of=/dev/nbd0 bs=512 count=1 oflag=direct
is "mounted again" mount -o ro /dev/nbd0 m
is "the same data" cmp data m/data
umount m
"$nbd" -d /dev/nbd0; free

# What is still in the memory of the device goes to the disk when the program is told to end.
truncate -s 20M b.raw
"$nbd" -v -c /dev/nbd0 -f raw b.raw 2>said & pid=$!
for _ in $(seq 100); do grep -q "is now connected" said && break; sleep 0.05; done
is "it says so" grep -qx "NBD device /dev/nbd0 is now connected to b.raw" said
dd if=data of=/dev/nbd0 bs=1M count=20 conv=nocreat status=none & wait $!
kill -TERM $pid; wait $pid
is "nothing is lost with TERM" cmp -n $((20 << 20)) data b.raw
is "the device is free" free
"$nbd" -d /dev/nbd0
truncate -s 0 b.raw; truncate -s 20M b.raw
"$nbd" -c /dev/nbd0 -f raw b.raw
dd if=data of=/dev/nbd0 bs=1M count=20 conv=nocreat status=none
is "disconnected with what was not sent yet" "$nbd" -d /dev/nbd0
is "and the program ends" free
is "nothing is lost with -d" cmp -n $((20 << 20)) data b.raw
is "nor any socket left" not ls /var/lock/qemu-nbd-nbd0
is "a device that is not one" not "$nbd" -c /dev/null -f raw b.raw
echo "$bad went wrong"
exit $bad
