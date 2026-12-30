#!/usr/bin/env bash
# Runs netspeed.py in a Debian 13, as root and with KVM, beside the QEMU of Debian: packaging/engine/netspeed.sh ENGINE IMG OUT [options of netspeed.py]
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
from=https://cloud.debian.org/images/cloud/trixie/latest name=debian-13-nocloud-amd64.qcow2
apt-get -qq update && DEBIAN_FRONTEND=noninteractive apt-get -qq install -y --no-install-recommends ca-certificates curl e2fsprogs fdisk iperf3 iproute2 iputils-ping python3 qemu-system-x86 seabios >/dev/null
mkdir -p /var/tmp/image && cd /var/tmp/image
curl -fsSL --retry 5 -O "$from/$name" -O "$from/SHA512SUMS"
grep " $name\$" SHA512SUMS | sha512sum -c
cd - >/dev/null
engine=$1 img=$2 out=$3
shift 3
python3 -B "$here/netspeed.py" "$engine" /usr/bin/qemu-system-x86_64 "$img" "/var/tmp/image/$name" "$out" "$@"
