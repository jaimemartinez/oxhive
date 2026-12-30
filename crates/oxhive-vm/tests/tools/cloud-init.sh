#!/bin/sh
# Would cloud-init take what Oxhive writes for it? As root, in a system with cloud-init that can be thrown away:
#   OXHIVE_TEST_SEEDS=/tmp/seeds cargo test -p oxhive-vm --lib seed::
#   docker run --rm -v /tmp/seeds:/seeds:ro -v $PWD/crates/oxhive-vm/tests/tools:/tools:ro ubuntu:24.04 /tools/cloud-init.sh
set -eu
if command -v apt-get >/dev/null; then
  apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends cloud-init >/dev/null
  flavour=debian output=netplan
else
  dnf install -y -q cloud-init >/dev/null
  flavour=rhel output=sysconfig
fi
. /etc/os-release
echo "== $PRETTY_NAME, $(cloud-init --version 2>&1)"
python=$(sed -n '1s/^#!//p' "$(command -v cloud-init)" | cut -d' ' -f1)
found=
for d in "${SEEDS:-/seeds}"/*/; do
  found=1
  echo "-- $(basename "$d")"
  said=$(cloud-init schema --config-file "$d/user-data" --annotate 2>&1) || { echo "$said"; exit 1; }
  if echo "$said" | grep -iE 'deprecat|error|invalid'; then echo "$said"; exit 1; fi
  if cloud-init schema --help | grep -q network-config; then
    said=$(cloud-init schema --schema-type network-config --config-file "$d/network-config" 2>&1) || { echo "$said"; exit 1; }
    echo "$said"
  fi
  out=$(mktemp -d)
  cloud-init devel net-convert -p "$d/network-config" -k yaml -d "$out" -D "$flavour" -O "$output" >/dev/null
  find "$out" -type f -exec sh -c 'echo "$1"; cat "$1"' sh {} \;
  grep -rqi '52:54:00:00:01:02' "$out" && grep -rqi '52:54:00:10:01:02' "$out"
  "$python" - "$d/user-data" "$flavour" <<'P'
import sys, yaml
from cloudinit import distros, helpers, stages
from cloudinit.distros import ug_util
from cloudinit.event import EventScope, EventType
from cloudinit.sources.DataSourceNoCloud import DataSourceNoCloud

cfg = yaml.safe_load(open(sys.argv[1]))
paths = helpers.Paths({"cloud_dir": "/tmp/cloud", "run_dir": "/tmp/run"})
name = "ubuntu" if sys.argv[2] == "debian" else "rhel"
distro = distros.fetch(name)(name, {"default_user": {"name": "image", "sudo": ["ALL=(ALL) ALL"], "groups": ["adm"], "shell": "/bin/bash", "lock_passwd": True}}, paths)
users, _ = ug_util.normalize_users_groups(cfg, distro)
who, about = ug_util.extract_default(users)
# What the image says of its user is not changed by what is there for others.
assert who == "ana" and list(users) == ["ana"], users
assert about["sudo"] == ["ALL=(ALL) ALL"] and about["groups"] in ("adm", ["adm"]) and about["shell"] == "/bin/bash" and about["lock_passwd"], users
# The cards are looked at again on each start, and the user data is what says so.
source = DataSourceNoCloud({}, distro, paths)
on = lambda cfg: stages.update_event_enabled(source, cfg, EventType.BOOT, EventScope.NETWORK)
assert on(cfg) and not on({})
print("user and starts as they should be")
P
done
[ -n "$found" ] || { echo "there is nothing in /seeds"; exit 1; }
