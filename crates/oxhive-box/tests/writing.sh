#!/bin/bash
# What the kernel does with a group with little memory that writes much: whether it ends its program, and how long it
# takes, with each way of holding back what is not written yet. It changes between kernels, so it says which one it is.
#   sudo crates/oxhive-box/tests/writing.sh [FOLDER on a real drive, with 3 GiB free]
# It needs busybox, dmsetup and systemd. Everything is done in its own folders and devices, and nothing if they exist.
set -u
REAL=${1:-/var/tmp}/obt-writing MEMORY=/dev/shm/obt-writing NAME=obt-writing
WAYS=${WAYS:-now half quarter eighth high} SIZES=${SIZES:-64 128 512} TIMES=${TIMES:-3}
D= LOOP=
close() {
  [ -n "$D" ] || return 0
  ! mountpoint -q "$D/m" || umount "$D/m" || exit 1
  ! [ -e "/dev/mapper/$NAME" ] || dmsetup remove --retry $NAME || exit 1
  [ -z "$LOOP" ] || losetup -d "$LOOP"
  rm -f "$D/disk.img"; rmdir "$D/m" "$D"; D= LOOP=
}
trap close EXIT; trap 'exit 1' TERM INT HUP
stop() { echo "stopped: $1"; exit 1; }
[ "$(id -u)" = 0 ] || stop "it needs root"
[ ! -e "/dev/mapper/$NAME" ] || stop "there is another one running"

# As the module opens the disks: ext4 over a linear device over a loop of a file.
open() {
  [ ! -e "$1" ] || stop "$1 exists already"
  mkdir -p "$1/m" && D=$1 && truncate -s 1200M "$D/disk.img" && mkfs.ext4 -q -F -m 0 "$D/disk.img" || stop "there is no disk"
  LOOP=$(losetup --find --show --direct-io=on "$D/disk.img" 2>/dev/null || losetup --find --show "$D/disk.img") || stop "there is no loop"
  dmsetup create $NAME --table "0 $((1200 * 2048)) $(sed "s|DEV|$LOOP|g" <<<"$2")" || stop "there is no device"
  mount -t ext4 -o nodev,nosuid,noatime "/dev/mapper/$NAME" "$D/m" && mountpoint -q "$D/m" || stop "it is not mounted, so nothing is written"
  BDI=/sys/class/bdi/$(dmsetup info -c --noheadings -o major,minor $NAME)
}
inside() { # MiB, way, order...
  local mb=$1 more=(); case $2 in high) more=(-p "MemoryHigh=$((mb * 7 / 8))M") ;; esac; shift 2
  timeout 60 systemd-run --scope -q -p "MemoryMax=${mb}M" -p MemorySwapMax=0 "${more[@]}" "$@" >/dev/null 2>&1
}
now() { date +%s%N; }

uname -r; free -m | sed -n 2p
echo "1 GiB written and saved: how it ended (137 is ended by the kernel, 124 is over a minute), and its time"
for drive in memory slow real; do
  case $drive in
    memory) open $MEMORY "linear DEV 0" ;;
    slow) modprobe dm-delay; open $MEMORY "delay DEV 0 0 DEV 0 ${DELAY:-5}" ;;
    real) open "$REAL" "linear DEV 0" ;;
  esac
  for mb in $SIZES; do for way in $WAYS; do
    echo 0 >"$BDI/strict_limit"; echo 100 >"$BDI/max_ratio"
    case $way in half) part=2 ;; quarter) part=4 ;; eighth) part=8 ;; *) part=0 ;; esac
    [ $part = 0 ] || { echo $((mb * 1048576 / part)) >"$BDI/max_bytes" && echo 1 >"$BDI/strict_limit"; } || { echo "this kernel has no limit for each drive"; continue; }
    line="$drive, $mb MiB, $way:"
    for _ in $(seq "$TIMES"); do
      rm -f "$D/m/big"; sync -f "$D/m"; since=$(now)
      inside "$mb" "$way" busybox dd if=/dev/zero of="$D/m/big" bs=1M count=1024 conv=fsync; end=$?
      line+="  $end $((($(now) - since) / 1000000)) ms"
      [ $end = 0 ] || line+=" with $(($(stat -c %s "$D/m/big") >> 20)) MiB"
    done
    echo "$line"
  done; done
  close
done
echo "a program that asks for memory without end, until it is ended"
for mb in $SIZES; do for way in now high; do since=$(now); inside "$mb" "$way" busybox tail /dev/zero; echo "$mb MiB, $way: $? $((($(now) - since) / 1000000)) ms"; done; done

# The opposite case: it always needs a little more than 7/8, and never all. It keeps that and asks for 4 MiB more, 300 times.
echo "a program that lives between 7/8 and its limit: how long the same work takes, and what the kernel tells of it"
live='
import mmap, sys, time
mb = int(sys.argv[1])
group = "/sys/fs/cgroup" + open("/proc/self/cgroup").read().strip().split("::")[1]
has = lambda: int(open(group + "/memory.current").read()) >> 20
kept = []
while has() < mb * 15 // 16 - 5:
    m = mmap.mmap(-1, 1 << 20); m.write(b"x" * (1 << 20)); kept.append(m)
most, since = has(), time.time()
for n in range(300):
    m = mmap.mmap(-1, 4 << 20)
    for at in range(0, 4 << 20, 4096): m[at] = 1
    m.close()
    if time.time() - since > 50: break
events = dict(l.split() for l in open(group + "/memory.events"))
print(f"{n + 1} times in {time.time() - since:.2f} s, keeping {most} MiB; high={events["high"]} max={events["max"]} ended={events["oom_kill"]};", open(group + "/memory.pressure").readline().strip(), file=open("/dev/fd/3", "w"))
'
for mb in 64 128 512; do for way in now high; do
  printf '%s MiB, %s: ' "$mb" "$way"
  inside "$mb" "$way" python3 -c "$live" "$mb" 3>&1; end=$?
  [ $end = 0 ] || echo "ended with $end"
done; done
