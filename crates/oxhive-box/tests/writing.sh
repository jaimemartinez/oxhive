#!/bin/bash
# What the kernel does with a group with little memory that writes much: whether it ends its program, and how long it
# takes, with each way of holding back what is not written yet. It changes between kernels, so it says which one it is.
#   sudo crates/oxhive-box/tests/writing.sh [FOLDER on a real drive, with 3 GiB free]
# When it ends one, it says what filled the memory. In the drives `memory` and `slow` that is `shmem`: the file of the disk itself is in
# memory, and the kernel counts it as of whoever writes. It is of this trial, because nobody keeps containers there. `unhelped` is
# a real drive where the file of the disk cannot be written directly, and goes through the memory once more. The others are made here
# over the real one, and `real-told` is the real one opened with sectors of 4 KiB: `sectors` is a drive with sectors of 4 KiB, opened as if they were of 512 bytes, and `sectors-told` with its own;
# `btrfs` keeps a checksum of what is in the file, `btrfs-told` does not, and `xfs` never does.
# It needs busybox, dmsetup and systemd. Everything is done in its own folders and devices, and nothing if they exist.
set -u
REAL=${1:-/var/tmp}/obt-writing MEMORY=/dev/shm/obt-writing NAME=obt-writing
WAYS=${WAYS:-now half quarter eighth high} SIZES=${SIZES:-16 32 64 128 512} DRIVES=${DRIVES:-memory slow real unhelped} TIMES=${TIMES:-3}
# How many MiB are written, or twice the memory if that is more: with less than its memory nobody would be ended. ONLY=drives leaves out the rest.
MANY=${MANY:-1024} ONLY=${ONLY:-}
D= LOOP= UNDER= why=
ON=${1:-/var/tmp}/obt-writing-under
close() { close_disk; close_under; }
close_under() {
  [ -n "$UNDER" ] || return 0
  ! mountpoint -q "$ON" || umount "$ON" || exit 1
  [ "$UNDER" = none ] || losetup -d "$UNDER"
  rm -f "$ON.img"; rmdir "$ON"; UNDER=
}
# Another file system over the real drive: the size of its sectors, and the order that makes it.
under() {
  local sector=$1; shift
  [ ! -e "$ON" ] && [ ! -e "$ON.img" ] || stop "$ON exists already"
  mkdir "$ON" && UNDER=none && truncate -s 3G "$ON.img" && UNDER=$(losetup --find --show --direct-io=on --sector-size "$sector" "$ON.img") && "$@" "$UNDER" >/dev/null \
    && mount "$UNDER" "$ON" && mountpoint -q "$ON" || stop "there is no $*"
}
close_disk() {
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
  mkdir -p "$1/m" && D=$1 && : >"$D/disk.img" && { [ -z "${4:-}" ] || chattr +C "$D/disk.img"; } && truncate -s 1200M "$D/disk.img" && mkfs.ext4 -q -F -m 0 "$D/disk.img" || stop "there is no disk"
  LOOP=$(losetup --find --show --direct-io=${3:-on} ${5:+--sector-size $5} "$D/disk.img" 2>/dev/null || losetup --find --show "$D/disk.img") || stop "there is no loop"
  dmsetup create $NAME --table "0 $((1200 * 2048)) $(sed "s|DEV|$LOOP|g" <<<"$2")" || stop "there is no device"
  mount -t ext4 -o nodev,nosuid,noatime "/dev/mapper/$NAME" "$D/m" && mountpoint -q "$D/m" || stop "it is not mounted, so nothing is written"
  BDI=/sys/class/bdi/$(dmsetup info -c --noheadings -o major,minor $NAME)
}
inside() { # MiB, way, order...
  local mb=$1 more=(); case $2 in high) more=(-p "MemoryHigh=$((mb * 7 / 8))M") ;; esac; shift 2
  timeout 60 systemd-run --scope -q -p "MemoryMax=${mb}M" -p MemorySwapMax=0 -p IOAccounting=yes "${more[@]}" "$@" >/dev/null 2>&1
}
now() { date +%s%N; }

uname -r; free -m | sed -n 2p
echo "what may wait: $(sysctl vm.dirty_ratio vm.dirty_background_ratio vm.dirty_bytes | tr '\n' ' '); $(grep -E '^(io|blkio|memory)\b' /proc/cgroups 2>/dev/null | tr '\t\n' ' ,')"
# Who the kernel counts what waits for: the node alone, or also each group. Where each group has its own, a limit of the drive counts there again.
counted() {
  mountpoint -q /sys/kernel/debug || mount -t debugfs none /sys/kernel/debug 2>/dev/null
  inside 64 now busybox dd if=/dev/zero of="$D/m/big" bs=1M count=400 conv=fsync & sleep 0.4
  echo "$1, what it counts while one writes: $(cat "/sys/kernel/debug/bdi/${BDI##*/}/wb_stats" 2>/dev/null | grep -E 'WbCgIno|WbDirtyThresh|WbDirtied|WbWritten' | tr -s ' \t\n' ' ')"
  wait $!
}
echo "At least $MANY MiB written and saved: how it ended (137 is ended by the kernel, 124 is over a minute and only slow), its time and its speed"
for drive in $DRIVES; do
  case $drive in
    memory) open $MEMORY "linear DEV 0" ;;
    slow) modprobe dm-delay; open $MEMORY "delay DEV 0 0 DEV 0 ${DELAY:-5}" ;;
    real) open "$REAL" "linear DEV 0" ;;
    real-told) open "$REAL" "linear DEV 0" on "" 4096 ;;
    unhelped) open "$REAL" "linear DEV 0" off ;;
    sectors) under 4096 mkfs.ext4 -q; open "$ON/obt" "linear DEV 0" ;;
    sectors-told) under 4096 mkfs.ext4 -q; open "$ON/obt" "linear DEV 0" on "" 4096 ;;
    btrfs) under 512 mkfs.btrfs -q; open "$ON/obt" "linear DEV 0" ;;
    btrfs-told) under 512 mkfs.btrfs -q; open "$ON/obt" "linear DEV 0" on whole ;;
    xfs) under 512 mkfs.xfs -q; open "$ON/obt" "linear DEV 0" ;;
    *) stop "there is no drive $drive" ;;
  esac
  echo "$drive: written directly: $(cat "/sys/block/${LOOP#/dev/}/loop/dio")"
  # What the drive gives to somebody without limits, to compare.
  since=$(now); busybox dd if=/dev/zero of="$D/m/big" bs=1M count=1024 conv=fsync 2>/dev/null
  echo "$drive, without a group: $((1024 * 1000 / (($(now) - since) / 1000000 + 1))) MiB/s"
  counted "$drive"
  for mb in $SIZES; do for way in $WAYS; do
    count=$((mb * 2 > MANY ? mb * 2 : MANY))
    echo 0 >"$BDI/strict_limit"; echo 100 >"$BDI/max_ratio"
    case $way in half) part=2 ;; quarter) part=4 ;; eighth) part=8 ;; *) part=0 ;; esac
    # A part of what this kernel lets wait, of whoever it counts it for, and not a number of bytes.
    case $way in share*) echo "${way#share}" >"$BDI/max_ratio" && echo 1 >"$BDI/strict_limit" || { echo "this kernel has no limit for each drive"; continue; } ;; esac
    [ $part = 0 ] || { echo $((mb * 1048576 / part)) >"$BDI/max_bytes" && echo 1 >"$BDI/strict_limit"; } || { echo "this kernel has no limit for each drive"; continue; }
    line="$drive, $mb MiB, $way:"
    for _ in $(seq "$TIMES"); do
      rm -f "$D/m/big"; sync -f "$D/m"; since=$(now)
      inside "$mb" "$way" busybox dd if=/dev/zero of="$D/m/big" bs=1M count=$count conv=fsync; end=$?
      took=$((($(now) - since) / 1000000 + 1)) wrote=$(($(stat -c %s "$D/m/big") >> 20))
      line+="  $end $took ms, $((wrote * 1000 / took)) MiB/s"
      [ $end != 137 ] || why=$(dmesg | tail -n 200 | grep -A60 'Memory cgroup stats for' | sed -nE 's/.*\] (anon|file|shmem|file_dirty|file_writeback) ([0-9]+)$/\1 \2/p' | tail -n 5 | awk '{printf "%s %d MiB, ", $1, $2 / 1048576}')
      [ $end = 0 ] || line+=" with $wrote MiB"
    done
    echo "$line${why:+  (${why%, })}"; why=
  done; done
  close
done
[ -z "$ONLY" ] || exit 0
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
