#!/bin/bash
# real.sh [TEST]... | whole | guide | page: the tests with real containers on a computer that is thrown away afterwards
# (Ubuntu 24.04 with sudo). It takes away the firewall that is there, so it only runs with CI=true.
set -euo pipefail
[ "${CI:-}" = true ] || { echo "This changes the network of the computer. If it can be thrown away, run it with CI=true" >&2; exit 2; }
cd "$(dirname "$0")/../../.."
sudo apt-get update -qq
sudo apt-get install -y -qq busybox-static dmsetup e2fsprogs iproute2 nftables xz-utils >/dev/null
# Docker closes the way out to whatever is not its own.
sudo systemctl stop docker.socket docker.service containerd.service 2>/dev/null || true
command -v runc >/dev/null || sudo apt-get install -y -qq runc >/dev/null
sudo nft flush ruleset
sudo modprobe -a loop dm_mod dm_snapshot || { sudo apt-get install -y -qq "linux-modules-extra-$(uname -r)" >/dev/null; sudo modprobe -a loop dm_mod dm_snapshot; }
uname -r; runc --version | head -1; systemctl --version | head -1; df -h / | tail -1
# `real.sh whole`: with the server and the module of networks, asked through the API. `real.sh guide`: the
# same with the case of docs/guide/18-containers.md, by its orders. `real.sh page`: that case pressed in the page, with Node 22 and Chrome.
if [ "${1:-}" = whole ] || [ "${1:-}" = guide ] || [ "${1:-}" = page ]; then
  sudo apt-get install -y -qq curl jq openssl tcpdump qemu-system-x86 qemu-utils >/dev/null
  cargo build --locked -p oxhive-box -p oxhive-net -p oxhive-vm
  sudo install -d -m 755 /var/tmp/oxhive-box-tests /var/tmp/oxhive-box-tests/bin
  for p in oxhive-box oxhive-net oxhive-vm; do sudo install -m 755 "${CARGO_TARGET_DIR:-target}/debug/$p" /var/tmp/oxhive-box-tests/bin/; done
  exec sudo env "PATH=$PATH" python3 -I crates/oxhive-box/tests/whole.py /var/tmp/oxhive-box-tests/bin /var/tmp/oxhive-box-tests/whole $([ "$1" = whole ] || echo "$1")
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
sudo env OXHIVE_BOX_TEST=1 OXHIVE_BOX_DIR=/var/tmp/oxhive-box-tests OXHIVE_BOX_PROGRAM=/var/tmp/oxhive-box-tests/bin/oxhive-box OXHIVE_BOX_IMAGES="${OXHIVE_BOX_IMAGES:-}" RUST_BACKTRACE=1 /var/tmp/oxhive-box-tests/bin/real --test-threads 1 --nocapture "$@"
