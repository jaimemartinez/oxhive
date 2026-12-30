#!/usr/bin/env bash
# Runs pairspeed.py in a Debian 13, as root and with KVM: packaging/engine/pairspeed.sh OUT [options of pairspeed.py]
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
from=https://cloud.debian.org/images/cloud/trixie/latest name=debian-13-nocloud-amd64.qcow2
apt-get -qq update && DEBIAN_FRONTEND=noninteractive apt-get -qq install -y --no-install-recommends ca-certificates curl e2fsprogs fdisk iperf3 iproute2 iputils-ping nftables python3 qemu-system-x86 qemu-utils seabios >/dev/null
mkdir -p /var/tmp/image
if [ ! -e "/var/tmp/image/$name" ]; then
  curl -fsSL --retry 5 --output-dir /var/tmp/image -O "$from/$name" -O "$from/SHA512SUMS"
  (cd /var/tmp/image && grep " $name\$" SHA512SUMS | sha512sum -c)
fi
out=$1
shift
python3 -B "$here/pairspeed.py" /usr/bin/qemu-img "/var/tmp/image/$name" "$out" "$@"
