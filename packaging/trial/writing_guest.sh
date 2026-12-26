#!/bin/bash
# Inside the machine of writing.py, as root: what its kernel does with containers that write fast, and what the module does with them,
# in each kind of file system. The drives come by their serials: `large` has sectors of 4 KiB.
at=$(dirname "$0")
# A port of its own: the first is the console, and the login that starts there hangs up whoever was writing.
stty -F /dev/ttyS1 raw -echo && exec >/dev/ttyS1 2>&1 || exit 1
echo "TRIAL SAYS: it began"
# The longest parts say nothing for minutes. This tells that the machine is alive, and each part has its own limit.
now=/run/trial-now; echo "the packages" >$now
while sleep 60; do echo "TRIAL TIME: $((SECONDS / 60)) min, in $(cat $now)"; done &
alive=$!; trap 'kill $alive' EXIT
broke() { echo "TRIAL BROKE: $1"; echo "TRIAL END"; exit 2; }
export DEBIAN_FRONTEND=noninteractive
# The system looks for updates by itself when it starts, and then nobody else can.
systemctl stop apt-daily.timer apt-daily-upgrade.timer apt-daily.service apt-daily-upgrade.service unattended-upgrades.service 2>/dev/null
{ { apt-get update -q || { sleep 20; apt-get update -q; }; } && timeout 900 apt-get install -qy -o DPkg::Lock::Timeout=300 busybox-static btrfs-progs dmsetup iproute2 nftables runc xfsprogs xz-utils; } >/var/tmp/apt.log 2>&1 || { tail -n 20 /var/tmp/apt.log; broke "the packages did not arrive"; }
modprobe -a loop dm_mod dm_snapshot dm_delay || broke "the kernel has no loop or no device mapper"
echo "TRIAL SAYS: $(. /etc/os-release; echo "$PRETTY_NAME"), kernel $(uname -r), $(losetup --version), $(runc --version | head -n 1)"
install -d -m 755 /var/tmp/bin
install -m 755 "$at/real" "$at/box" "$at/writing.sh" /var/tmp/bin/ || broke "the programs are not there"
declare -A on=([ext4]=/var/tmp/ext4)
for kind in large xfs btrfs; do
  dev=/dev/disk/by-id/virtio-$kind
  [ -b "$dev" ] || broke "there is no drive $kind"
  case $kind in large) mkfs.ext4 -q "$dev" ;; *) "mkfs.$kind" -q "$dev" ;; esac
  mkdir -p "/mnt/$kind" && mount "$dev" "/mnt/$kind" && mountpoint -q "/mnt/$kind" || broke "$kind is not mounted"
  on[$kind]=/mnt/$kind/box
done
[ "$(blockdev --getss /dev/disk/by-id/virtio-large)" = 4096 ] || broke "the drive with large sectors does not have them"

echo "TRIAL SAYS: the kernel alone"; echo "the kernel alone" >$now
export ONLY=drives MANY=256 TIMES=2
if [ -e "$at/compare" ]; then
  # Only to compare the ways of holding back, on a drive that is fast, one that is slow and one that goes through the memory.
  WAYS="now quarter share100 share50 share25" SIZES="16 64 128 512" DRIVES="real slow memory btrfs" timeout 6000 /var/tmp/bin/writing.sh /var/tmp || broke "the ways could not be compared"
  echo "TRIAL DONE"; exit 0
fi
# First what decides: whether this kernel ends anybody without a limit, and what each limit costs.
WAYS="now quarter share100" SIZES="16 32 64 128 512" DRIVES=real timeout 2400 /var/tmp/bin/writing.sh /var/tmp || broke "it could not be measured with each limit"
WAYS="now share100" SIZES="64 128" DRIVES="unhelped sectors sectors-told btrfs btrfs-told xfs" timeout 2400 /var/tmp/bin/writing.sh /var/tmp || broke "the drives could not be measured"
WAYS=share100 SIZES="64 128" DRIVES="real real-told" timeout 900 /var/tmp/bin/writing.sh /mnt/large || broke "the drive with large sectors could not be measured"
for kind in ext4 large xfs btrfs; do
  echo "TRIAL SAYS: the module, with its data in $kind"; echo "the module in $kind" >$now
  install -d -m 755 "${on[$kind]}"
  if timeout 900 env OXHIVE_BOX_TEST=1 OXHIVE_BOX_DIR="${on[$kind]}" OXHIVE_BOX_PROGRAM=/var/tmp/bin/box RUST_BACKTRACE=1 /var/tmp/bin/real --exact writing_fast_ends_nobody --nocapture; then
    echo "TRIAL ok: $kind"
  else
    echo "TRIAL FAIL: $kind (it ended with $?)"
  fi
done
echo "TRIAL DONE"
