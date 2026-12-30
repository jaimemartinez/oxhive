#!/usr/bin/env bash
# Runs debian.py in a Debian 13 without QEMU, as root and with KVM: packaging/engine/debian.sh ENGINE IMG OUT
# With FIRMWARE="seabios ovmf" it starts it again with each of those, and the boot loader of the image.
# With DISK="ahci ide" it starts it again with its disk, and a CD, in each of those controllers.
# With BESIDE=N it puts there Debian's QEMU after that, and does N turns of each one, with each of those firmwares in both programs, or with none.
# With WITH=--net it has a network too.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
from=https://cloud.debian.org/images/cloud/trixie/latest name=debian-13-nocloud-amd64.qcow2
apt-get -qq update && DEBIAN_FRONTEND=noninteractive apt-get -qq install -y --no-install-recommends ca-certificates curl e2fsprogs fdisk iproute2 python3 >/dev/null
mkdir -p /var/tmp/image && cd /var/tmp/image
curl -fsSL --retry 5 -O "$from/$name" -O "$from/SHA512SUMS"
grep " $name\$" SHA512SUMS | sha512sum -c
cd - >/dev/null
python3 -B "$here/debian.py" "$1" "$2" "/var/tmp/image/$name" "$3" ${WITH:-}
for f in ${FIRMWARE:-}; do
    DEBIAN_FRONTEND=noninteractive apt-get -qq install -y --no-install-recommends seabios ovmf >/dev/null
    echo "== with $f"
    python3 -B "$here/debian.py" "$1" "$2" "/var/tmp/image/$name" "$3/$f" --firmware "$f" ${WITH:-}
done
for d in ${DISK:-}; do
    echo "== with its disk in $d"
    python3 -B "$here/debian.py" "$1" "$2" "/var/tmp/image/$name" "$3/$d" --disk "$d"
done
[ -n "${BESIDE:-}" ] || exit 0
DEBIAN_FRONTEND=noninteractive apt-get -qq install -y --no-install-recommends qemu-system-x86 seabios >/dev/null
qemu-system-x86_64 -version | head -1
for f in ${FIRMWARE:-none}; do
    [ "$f" = none ] && with=() || with=(--firmware "$f")
    echo "== beside the QEMU of Debian, firmware: $f"
    python3 -B "$here/debian.py" "$1" "$2" "/var/tmp/image/$name" "$3/beside-$f" --beside "$(command -v qemu-system-x86_64)" --turns "$BESIDE" "${with[@]}" ${WITH:-}
done
for d in ${DISK:-}; do
    echo "== beside, with its disk in $d"
    python3 -B "$here/debian.py" "$1" "$2" "/var/tmp/image/$name" "$3/beside-$d" --beside "$(command -v qemu-system-x86_64)" --turns "$BESIDE" --disk "$d"
done
