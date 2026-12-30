#!/bin/bash
# real.sh [TEST]... | whole: the tests with real containers on a computer that is thrown away afterwards
# (Ubuntu 24.04 with sudo). It takes away the firewall that is there, so it only runs with CI=true.
set -euo pipefail
[ "${CI:-}" = true ] || { echo "This changes the network of the computer. If it can be thrown away, run it with CI=true" >&2; exit 2; }
cd "$(dirname "$0")/../../.."
sudo apt-get update -qq
sudo apt-get install -y -qq busybox-static dmsetup gcc libc6-dev e2fsprogs iproute2 nftables xz-utils >/dev/null
# What translates programs for ARM: one package or the other, with the distribution.
sudo apt-get install -y -qq --no-install-recommends qemu-user-static >/dev/null
command -v runc >/dev/null || sudo apt-get install -y -qq runc >/dev/null
# Docker closes the way out to whatever is not its own.
sudo systemctl stop docker.socket docker.service containerd.service 2>/dev/null || true
sudo nft flush ruleset
packaging/trial/modules.sh loop dm_mod dm_snapshot
uname -r; runc --version | head -1; systemctl --version | head -1; df -h / | tail -1
# `real.sh whole`: with the server and the module of networks, asked through the API.
if [ "${1:-}" = whole ]; then
  [ "$(uname -m)" = aarch64 ] && qemu="qemu-system-arm qemu-efi-aarch64" || qemu=qemu-system-x86
  sudo apt-get install -y -qq $qemu qemu-utils ipxe-qemu >/dev/null
  cargo build --locked -p oxhive-box -p oxhive-net -p oxhive-vm
  sudo install -d -m 755 /var/tmp/oxhive-box-tests /var/tmp/oxhive-box-tests/bin
  for p in oxhive-box oxhive-net oxhive-vm; do sudo install -m 755 "${CARGO_TARGET_DIR:-target}/debug/$p" /var/tmp/oxhive-box-tests/bin/; done
  exec sudo env "PATH=$PATH" python3 -I crates/oxhive-box/tests/whole.py /var/tmp/oxhive-box-tests/bin /var/tmp/oxhive-box-tests/whole
fi
cargo test --locked -p oxhive-box --test real --no-run
# The programs that it built, told by cargo itself: the test and the module.
built=$(cargo test --locked -p oxhive-box --test real --no-run --message-format=json 2>/dev/null | python3 -c '
import json, sys
found = {m["target"]["name"]: m["executable"] for m in map(json.loads, sys.stdin) if m.get("executable") and (m["target"]["kind"] == ["test"] or not m["profile"]["test"])}
print(found["real"], found["oxhive-box"])')
read -r test module <<<"$built"
# The home of whoever builds it may be closed to others, and downloads run as a user without privileges.
sudo install -d -m 755 /var/tmp/oxhive-box-tests /var/tmp/oxhive-box-tests/bin
sudo install -m 755 "$test" /var/tmp/oxhive-box-tests/bin/real
sudo install -m 755 "$module" /var/tmp/oxhive-box-tests/bin/oxhive-box
images="system:debian/trixie nginx linux/386=nginx linux/arm64=nginx linux/arm/v7=redis"
if [ "$(uname -m)" = aarch64 ]; then
  images="system:debian/trixie nginx"
  # Its kernel only takes this name if the processor runs programs of 32 bits.
  if setarch linux32 true 2>/dev/null; then images="$images linux/arm/v7=redis linux/arm/v6=redis:alpine"; else echo "This processor does not run programs of 32 bits"; fi
fi
sudo env OXHIVE_BOX_DIR=/var/tmp/oxhive-box-tests OXHIVE_BOX_PROGRAM=/var/tmp/oxhive-box-tests/bin/oxhive-box OXHIVE_BOX_IMAGES="${OXHIVE_BOX_IMAGES:-$images}" RUST_BACKTRACE=1 /var/tmp/oxhive-box-tests/bin/real --ignored --test-threads 1 --nocapture "$@"
