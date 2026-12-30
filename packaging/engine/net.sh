#!/usr/bin/env bash
# Runs net.py in a Debian 13 without QEMU, as root and with KVM: packaging/engine/net.sh ENGINE IMG OUT [options of net.py]
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
from=https://cloud.debian.org/images/cloud/trixie/latest name=debian-13-nocloud-amd64.qcow2
apt-get -qq update && DEBIAN_FRONTEND=noninteractive apt-get -qq install -y --no-install-recommends ca-certificates curl e2fsprogs fdisk iproute2 python3 >/dev/null
mkdir -p /var/tmp/image && cd /var/tmp/image
curl -fsSL --retry 5 -O "$from/$name" -O "$from/SHA512SUMS"
grep " $name\$" SHA512SUMS | sha512sum -c
cd - >/dev/null
engine=$1 img=$2 out=$3
shift 3
kernel=$(apt-cache depends linux-image-amd64 | sed -n 's/.*Depends: \(linux-image-[0-9][^ ]*\)$/\1/p' | head -1)
rm -f /var/tmp/image/linux-image-*.deb
(cd /var/tmp/image && apt-get -qq download "$kernel")
python3 -B "$here/net.py" "$engine" "$img" "/var/tmp/image/$name" "$out" --kernel "$(ls /var/tmp/image/linux-image-*.deb)" "$@"
