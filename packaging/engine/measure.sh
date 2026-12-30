#!/usr/bin/env bash
# Measures the QEMU of Debian 13 as Oxhive starts it, or ours against it: the arguments are those of against.py, whose folder of results is /src.
#
#   packaging/engine/measure.sh measure OUT.json qemu-system-x86_64
#
# On a computer with KVM that is thrown away after: the container has all the rights over it.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
exec docker run --rm --privileged --cgroupns=host --pid=host --network none -v /sys/fs/cgroup:/sys/fs/cgroup:rw -v /sys/kernel/debug:/sys/kernel/debug -v "$here:/src" -w /src "${IMAGE:-engine-measure}" python3 -B packaging/engine/against.py "$@"
