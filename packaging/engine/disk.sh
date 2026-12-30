#!/usr/bin/env bash
# Runs disk.py, or the one that TRY says, in a container of Debian 13, on a computer with KVM: packaging/engine/disk.sh PROGRAM
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
docker build -q -t engine-disk - <<'D'
FROM debian:13
RUN apt-get -qq update && DEBIAN_FRONTEND=noninteractive apt-get -qq install -y --no-install-recommends qemu-system-x86 qemu-utils seabios python3 busybox-static cpio kmod xz-utils e2fsprogs fio virtiofsd linux-perf strace >/dev/null
RUN mkdir /kernels && cd /kernels && n=$(apt-cache depends linux-image-cloud-amd64 | sed -n 's/^ *Depends: \(linux-image-[^: ]*\).*/\1/p' | head -1) && apt-get -qq download "$n" && ls -l
D
# The images are in the file system of the computer, not in that of the container, that is made of layers.
place=$(mktemp -d /var/tmp/engine-disk.XXXXXX)
# With RAM=1 they are in a drive of memory, so that no drive is the limit of what is measured.
if [ "${RAM:-}" = 1 ]; then
    if modprobe brd rd_nr=1 rd_size=5242880 2>/dev/null && [ -b /dev/ram0 ]; then drive=/dev/ram0; else
        truncate -s 5G /dev/shm/engine-disk
        drive=$(losetup -f --show /dev/shm/engine-disk)
    fi
    mkfs.ext4 -q -F "$drive"
    mount "$drive" "$place"
fi
trap '[ "${RAM:-}" != 1 ] || umount "$place"; rm -rf "$place"' EXIT
df -T "$place"
# With ONLY=0,1 the program and its guest have no more processors than those.
docker run --rm ${ONLY:+--cpuset-cpus "$ONLY"} --privileged --network none --shm-size 6g -v "$here:/src" -v "$place:/var/tmp" -w /src engine-disk python3 -B "packaging/engine/${TRY:-disk.py}" "$@"
