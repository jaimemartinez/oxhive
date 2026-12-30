#!/usr/bin/env bash
# Builds the QEMU that our engine is measured against, whole, and writes down every test, machine, device and processor that it has.
# It changes the system where it runs, so it only does it in a container that is thrown away after.
#
#   docker run --rm --device /dev/kvm -v "$PWD:/src" -w /src debian:13 bash packaging/engine/judge.sh WORK [--run MINUTES]
#
# WORK/out/raw.json is what inventory.py reads. With --run, those that do not need anything from the Internet are run too with the QEMU in C, for no
# longer than that: what fails there does not count against ours.
set -euo pipefail
[ -e /.dockerenv ] && [ "$(id -u)" = 0 ] && grep -q '^VERSION_CODENAME=trixie$' /etc/os-release || { echo "it only runs as root in a container of Debian 13: see the beginning of this file" >&2; exit 1; }
own=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
work=$(realpath -m "${1:?the folder to work in}") minutes=0
[ "${2:-}" != --run ] || minutes=${3:?how many minutes}
export DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8
sed 's/^Types: deb$/Types: deb-src/' /etc/apt/sources.list.d/debian.sources >/etc/apt/sources.list.d/source.sources
apt-get -qq update
apt-get -qq build-dep -y --no-install-recommends qemu >/dev/null
apt-get -qq install -y --no-install-recommends build-essential ccache curl gpg gpgv dirmngr xz-utils bzip2 python3 python3-venv python3-pip git gdb-multiarch libgvnc-1.0-dev socat dbus xorriso swtpm >/dev/null
bash "$own/source.sh" "$work"
mkdir -p "$work/build" "$work/out"
cd "$work/build"
export PATH=/usr/lib/ccache:$PATH CCACHE_DIR=${CCACHE_DIR:-$work/ccache} CCACHE_MAXSIZE=4G
began=$SECONDS
[ -e build.ninja ] || ../qemu/configure --disable-docs --disable-debug-info --enable-plugins --disable-werror >"$work/out/configure.log" 2>&1 || { tail -40 "$work/out/configure.log"; exit 1; }
make -j"$(nproc)" >"$work/out/build.log" 2>&1 || { grep -nE -A8 '(error:|FAILED)' "$work/out/build.log" | head -80; tail -30 "$work/out/build.log"; exit 1; }
make -j"$(nproc)" check-build >>"$work/out/build.log" 2>&1 || { tail -40 "$work/out/build.log"; exit 1; }
echo "built in $((SECONDS - began)) s"
ccache -s | head -5
python3 -B "$own/list.py" "$work/qemu" "$work/build" "$work/out/raw.json"
python3 -B "$own/answers.py" "$work/build" "$work/out/answers" || echo "what it says of itself was not all written"
if [ "$minutes" != 0 ]; then
    # Some of the tests refuse to run as root.
    useradd -m judge 2>/dev/null || true
    chown -R judge: "$work/build"
    [ ! -e /dev/kvm ] || chmod 666 /dev/kvm
    runuser -u judge -- timeout -s INT "${minutes}m" pyvenv/bin/meson test --no-rebuild -t 3 --num-processes "$(nproc)" --suite unit --suite softfloat --suite qapi-schema --suite decodetree --suite qtest --suite block >"$work/out/run.log" 2>&1 || true
    tail -60 "$work/out/run.log"
    cp meson-logs/testlog.junit.xml meson-logs/testlog.json "$work/out/" || true
    # What fails is tried again three times as it was, and three without KVM: a KVM inside another machine has faults of its own.
    mapfile -t failed < <(python3 -c 'import json, sys
for l in open(sys.argv[1], encoding="utf-8"):
    t = json.loads(l)
    if t["result"] not in ("OK", "SKIP", "EXPECTEDFAIL"): print(t["name"].split(" / ")[-1])' "$work/out/testlog.json")
    if [ "${#failed[@]}" != 0 ]; then
        for how in kvm translated; do
            [ "$how" = kvm ] || [ ! -e /dev/kvm ] || chmod 000 /dev/kvm
            runuser -u judge -- pyvenv/bin/meson test --no-rebuild -t 3 --repeat 3 --num-processes 1 --logbase "again-$how" "${failed[@]}" >"$work/out/again-$how.log" 2>&1 || true
            echo "what failed, again, $how:"
            grep -E '^ *[0-9]+/[0-9]+ ' "$work/out/again-$how.log" || tail -5 "$work/out/again-$how.log"
            cp "meson-logs/again-$how.json" "$work/out/" || true
        done
    fi
fi
