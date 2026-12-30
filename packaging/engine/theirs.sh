#!/usr/bin/env bash
# Judges a program of ours with the tests of QEMU 10.0.16, as they are. They are GPL and stay outside this repository, and nothing of them is shown: only names and results.
#
#   docker run --rm --device /dev/kvm -v "$PWD:/src" -w /src debian:13 bash packaging/engine/theirs.sh FOLDER PROGRAMS OUT [FAMILY...]
#
# FOLDER: where the tests are built, once. PROGRAMS: a folder with ours, under the names that QEMU gives to its own: `qemu-system` for all the qemu-system-*, and
# qemu-img, qemu-io and so on when there are. OUT: the results. FAMILY: qtest, qtest/x86_64, qtest/x86_64/qmp-test... Without any, all.
set -euo pipefail
[ -e /.dockerenv ] && [ "$(id -u)" = 0 ] && grep -q '^VERSION_CODENAME=trixie$' /etc/os-release || { echo "it only runs as root in a container of Debian 13: see the beginning of this file" >&2; exit 1; }
own=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
work=$(realpath -m "${1:?the folder of the tests}") ours=$(realpath -e "${2:?the folder with our programs}") out=$(realpath -m "${3:?where the results go}")
shift 3
export DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8
cases=$own/../../docs/engine-specs/CASES.tsv
mkdir -p "$work" "$out"
mapfile -t wanted < <(python3 -B "$own/theirs.py" programs "$cases" "$@" 2>/dev/null || { apt-get -qq update >&2; apt-get -qq install -y --no-install-recommends python3 >/dev/null; python3 -B "$own/theirs.py" programs "$cases" "$@"; })
if [ "${#wanted[@]}" != 0 ]; then
    began=$SECONDS
    sed 's/^Types: deb$/Types: deb-src/' /etc/apt/sources.list.d/debian.sources >/etc/apt/sources.list.d/source.sources
    apt-get -qq update
    apt-get -qq build-dep -y --no-install-recommends qemu >/dev/null
    apt-get -qq install -y --no-install-recommends build-essential curl gpg gpgv dirmngr xz-utils bzip2 python3 python3-venv python3-pip git libgvnc-1.0-dev dbus >/dev/null
    # No line of what the building says is shown: it could be of the source.
    log=$work/build.log
    bash "$own/source.sh" "$work" >"$log" 2>&1 || { echo "the source of the tests did not arrive whole"; exit 1; }
    mkdir -p "$work/build"
    cd "$work/build"
    [ -e build.ninja ] || ../qemu/configure --disable-docs --disable-debug-info --disable-werror >>"$log" 2>&1 || { echo "the tests were not configured: whoever may read it has it in build.log"; exit 1; }
    ninja "${wanted[@]/#/tests/qtest/}" >>"$log" 2>&1 || { echo "a test was not built: whoever may read it has it in build.log"; exit 1; }
    echo "${#wanted[@]} programs of tests built in $((SECONDS - began)) s"
fi
# A folder with the tests, what they read, and no program of QEMU. What they build of it by themselves was not asked for above, and is not brought.
place=$(mktemp -d)
mkdir -p "$place/run/tests/qtest" "$place/traps"
for t in "${wanted[@]}"; do cp "$work/build/tests/qtest/$t" "$place/run/tests/qtest/"; done
if [ "${#wanted[@]}" != 0 ]; then
    cp -rL "$work/build/tests/data" "$place/run/tests/"
    cp -rL "$work/build/pc-bios" "$place/run/"
    cp "$work/qemu/tests/dbus-vmstate-daemon.sh" "$place/run/tests/"
fi
install -m 755 -t "$place" "$own/theirs.py"
install -m 644 -t "$place" "$cases"
[ ! -e "$own/../../docs/engine-specs/EQUALS.tsv" ] || install -m 644 -t "$place" "$own/../../docs/engine-specs/EQUALS.tsv"
[ ! -e "$ours/equals.log" ] || install -m 644 -t "$place" "$ours/equals.log"
cp -r "$ours" "$place/ours"
useradd -m judge 2>/dev/null || true
[ ! -e /dev/kvm ] || chmod 666 /dev/kvm
chown -R judge: "$place"
# What is left of QEMU in this container is closed while the judge looks.
chmod 700 "$work"
cd "$place/run"
status=0
runuser -u judge -- env HOME=/home/judge python3 -B "$place/theirs.py" judge "$place" "$@" || status=$?
cp "$place/results.tsv" "$place/results.md" "$out/" 2>/dev/null || true
exit "$status"
