#!/bin/bash
# Runs a command in a Debian 13 of its own, with its kernel, in a machine of this computer.
#   in-debian.sh FOLDER "PACKAGES" COMMAND
# FOLDER is copied to /work, where the command runs, as a user that can use sudo without a password. How the
# command ends is how this ends. It needs KVM, QEMU, genisoimage and ssh, and downloads the image of Debian.
set -euo pipefail
folder=$1 packages=$2 command=$3
dir=$(mktemp -d); server=
trap '[ -z "$server" ] || kill "$server" 2>/dev/null; rm -rf "$dir"' EXIT
from=https://cloud.debian.org/images/cloud/trixie/latest name=debian-13-generic-amd64.qcow2
curl -sSfL --retry 3 -o "$dir/$name" "$from/$name"
curl -sSfL --retry 3 "$from/SHA512SUMS" | grep " $name\$" | (cd "$dir" && sha512sum -c)
qemu-img create -q -f qcow2 -b "$dir/$name" -F qcow2 "$dir/disk" 30G
ssh-keygen -q -t ed25519 -N '' -f "$dir/key"
mkdir "$dir/seed"
printf 'instance-id: trial\nlocal-hostname: trial\n' > "$dir/seed/meta-data"
printf '#cloud-config\nssh_authorized_keys: ["%s"]\n' "$(cat "$dir/key.pub")" > "$dir/seed/user-data"
genisoimage -quiet -V cidata -J -R -o "$dir/seed.iso" "$dir/seed"
port=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
qemu-system-x86_64 -accel kvm -cpu host -smp 4 -m 6G -display none -serial "file:$dir/console" \
  -drive "file=$dir/disk,if=virtio,cache=unsafe" -drive "file=$dir/seed.iso,format=raw,if=virtio,readonly=on" \
  -netdev "user,id=n,hostfwd=tcp:127.0.0.1:$port-:22" -device virtio-net-pci,netdev=n &
server=$!
there() { ssh -i "$dir/key" -p "$port" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=8 -o ServerAliveInterval=30 -o ServerAliveCountMax=20 debian@127.0.0.1 "$@"; }
for i in $(seq 100); do there true 2>/dev/null && break; [ "$i" -lt 100 ] || { tail -50 "$dir/console"; exit 1; }; sleep 3; done
there 'cloud-init status --wait > /dev/null; . /etc/os-release; echo "$PRETTY_NAME, $(uname -r)"; ls -l /dev/kvm' || true
there "sudo apt-get update -q > /dev/null && sudo DEBIAN_FRONTEND=noninteractive apt-get install -yq --no-install-recommends -o DPkg::Lock::Timeout=300 $packages > /tmp/apt.log 2>&1 || { tail -30 /tmp/apt.log; exit 1; }"
there 'sudo mkdir /work && sudo chown debian /work; [ ! -e /dev/kvm ] || sudo chmod 666 /dev/kvm'
tar -C "$folder" -c . | there 'tar -C /work -x'
there "cd /work && $command" < /dev/null
