#!/usr/bin/env bash
# Runs disk.py in a container of Debian 13, on a computer with KVM: packaging/engine/disk.sh PROGRAM
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
docker build -q -t engine-disk - <<'D'
FROM debian:13
RUN apt-get -qq update && DEBIAN_FRONTEND=noninteractive apt-get -qq install -y --no-install-recommends qemu-system-x86 qemu-utils seabios python3 busybox-static cpio kmod xz-utils e2fsprogs fio >/dev/null
RUN mkdir /kernels && cd /kernels && n=$(apt-cache depends linux-image-cloud-amd64 | sed -n 's/^ *Depends: \(linux-image-[^: ]*\).*/\1/p' | head -1) && apt-get -qq download "$n" && ls -l
D
# The images are in the file system of the computer, not in that of the container, that is made of layers.
place=$(mktemp -d /var/tmp/engine-disk.XXXXXX)
trap 'rm -rf "$place"' EXIT
df -T "$place"
docker run --rm --privileged --network none --shm-size 6g -v "$here:/src" -v "$place:/var/tmp" -w /src engine-disk python3 -B packaging/engine/disk.py "$@"
