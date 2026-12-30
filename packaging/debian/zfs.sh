#!/usr/bin/env bash
# ZFS in this node, as somebody who has our image installs it: Debian gives its source, in contrib, and it is built here for the kernel that
# there is. It takes some minutes. Only for a computer that is thrown away.
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
k=$(uname -r)
echo 'deb http://deb.debian.org/debian trixie main contrib' | sudo tee /etc/apt/sources.list.d/zfs.list >/dev/null
sudo apt-get update -q >/dev/null
# The archive only keeps the last kernel, and this one can be of before.
if ! apt-cache show "linux-headers-$k" >/dev/null 2>&1; then
    # DAY: for whoever sends this text to another computer.
    day=${DAY:-$(cat "$(dirname "$0")/../iso/day")} at=https://snapshot.debian.org/archive
    printf 'deb [check-valid-until=no] %s trixie main\ndeb [check-valid-until=no] %s trixie-security main\n' "$at/debian/$day" "$at/debian-security/$day" | sudo tee -a /etc/apt/sources.list.d/zfs.list >/dev/null
    sudo apt-get -o Acquire::Retries=8 update -q >/dev/null
fi
sudo -E apt-get install -qy --no-install-recommends "linux-headers-$k" zfs-dkms zfsutils-linux >/tmp/zfs.log 2>&1 || { tail -n 40 /tmp/zfs.log; echo "BROKE: ZFS is not installed"; exit 2; }
sudo modprobe zfs || { sudo sh -c 'tail -n 40 /var/lib/dkms/zfs/*/build/make.log'; echo "BROKE: ZFS was not built for $k"; exit 2; }
echo "ZFS $(cat /sys/module/zfs/version) with the kernel $k"
