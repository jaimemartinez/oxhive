#!/usr/bin/env bash
# Runs debian.py in a Debian 13 without QEMU, as root and with KVM: packaging/engine/debian.sh ENGINE IMG OUT
# With FIRMWARE="seabios ovmf" it starts it again with each of those, and the boot loader of the image.
# With ENCRYPTED="luks qcow2" it starts it from an encrypted disk of each of those kinds, by the firmware of UEFI.
# With BESIDE=N it puts there Debian's QEMU after that, and does N turns of each one, with each of those firmwares in both programs, or with none.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
from=https://cloud.debian.org/images/cloud/trixie/latest name=debian-13-nocloud-amd64.qcow2
apt-get -qq update && DEBIAN_FRONTEND=noninteractive apt-get -qq install -y --no-install-recommends ca-certificates curl e2fsprogs fdisk python3 >/dev/null
mkdir -p /var/tmp/image && cd /var/tmp/image
curl -fsSL --retry 5 -O "$from/$name" -O "$from/SHA512SUMS"
grep " $name\$" SHA512SUMS | sha512sum -c
cd - >/dev/null
python3 -B "$here/debian.py" "$1" "$2" "/var/tmp/image/$name" "$3"
for f in ${FIRMWARE:-}; do
    DEBIAN_FRONTEND=noninteractive apt-get -qq install -y --no-install-recommends seabios ovmf >/dev/null
    echo "== with $f"
    python3 -B "$here/debian.py" "$1" "$2" "/var/tmp/image/$name" "$3/$f" --firmware "$f"
done
for e in ${ENCRYPTED:-}; do
    DEBIAN_FRONTEND=noninteractive apt-get -qq install -y --no-install-recommends ovmf >/dev/null
    echo "== from an encrypted disk: $e"
    python3 -B "$here/debian.py" "$1" "$2" "/var/tmp/image/$name" "$3/encrypted-$e" --encrypted "$e" --firmware ovmf
done
[ -n "${BESIDE:-}" ] || exit 0
DEBIAN_FRONTEND=noninteractive apt-get -qq install -y --no-install-recommends qemu-system-x86 seabios >/dev/null
qemu-system-x86_64 -version | head -1
for f in ${FIRMWARE:-none}; do
    [ "$f" = none ] && with=() || with=(--firmware "$f")
    echo "== beside the QEMU of Debian, firmware: $f"
    python3 -B "$here/debian.py" "$1" "$2" "/var/tmp/image/$name" "$3/beside-$f" --beside "$(command -v qemu-system-x86_64)" --turns "$BESIDE" "${with[@]}"
done
for e in ${ENCRYPTED:-}; do
    echo "== beside the QEMU of Debian, from an encrypted disk: $e"
    python3 -B "$here/debian.py" "$1" "$2" "/var/tmp/image/$name" "$3/beside-encrypted-$e" --beside "$(command -v qemu-system-x86_64)" --turns "$BESIDE" --encrypted "$e" --firmware ovmf
done
