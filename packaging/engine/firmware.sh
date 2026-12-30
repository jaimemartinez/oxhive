#!/usr/bin/env bash
# Runs firmware.py, or the one that WHAT names (flash), in a container of Debian 13, on a computer with KVM: packaging/engine/firmware.sh PROGRAM
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
docker build -q -t engine-firmware - <<'D'
FROM debian:13
RUN apt-get -qq update && DEBIAN_FRONTEND=noninteractive apt-get -qq install -y --no-install-recommends qemu-system-x86 seabios ovmf python3 busybox-static cpio gcc libc6-dev-i386 shim-signed grub-efi-amd64-signed mtools sbsigntool swtpm >/dev/null
RUN mkdir /kernels && cd /kernels && n=$(apt-cache depends linux-image-cloud-amd64 | sed -n 's/^ *Depends: \(linux-image-[^: ]*\).*/\1/p' | head -1) && apt-get -qq download "$n" && ls -l
D
exec docker run --rm --privileged --network none --shm-size 3g -v "$here:/src" -w /src engine-firmware python3 -B "packaging/engine/${WHAT:-firmware}.py" "$@"
