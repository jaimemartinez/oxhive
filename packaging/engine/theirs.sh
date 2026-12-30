#!/usr/bin/env bash
# Runs the qtest programs of QEMU, as they are, with another program in the place of qemu-system-x86_64. The programs are GPL and stay outside this repository.
#
#   docker run --rm --device /dev/kvm -v "$PWD:/src" -w /src debian:13 bash packaging/engine/theirs.sh FOLDER PROGRAM [TEST...]
#
# FOLDER is kept from one time to the next: the first one builds the tests there, without the emulator, and the others only run them. In a job of GitHub it goes
# in a cache (path FOLDER/kept), and never in an artifact. Whoever writes the engine runs this, reads what it prints and does not open FOLDER.
# Without TEST, all. JOBS=N cases at once, SECONDS_EACH=N for each one (120).
set -euo pipefail
[ -e /.dockerenv ] && [ "$(id -u)" = 0 ] && grep -q '^VERSION_CODENAME=trixie$' /etc/os-release || { echo "it only runs as root in a container of Debian 13: see the beginning of this file" >&2; exit 1; }
own=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
work=$(realpath -m "${1:?the folder that is kept}") program=$(realpath -e "${2:?the program that is tried}")
shift 2
export DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8
kept=$work/kept
if [ ! -e "$kept/whole" ]; then
    echo "building the tests, once"
    sed 's/^Types: deb$/Types: deb-src/' /etc/apt/sources.list.d/debian.sources >/etc/apt/sources.list.d/source.sources
    apt-get -qq update
    apt-get -qq build-dep -y --no-install-recommends qemu >/dev/null
    apt-get -qq install -y --no-install-recommends build-essential curl gpg gpgv dirmngr xz-utils bzip2 python3 python3-venv python3-pip git libgvnc-1.0-dev >/dev/null
    bash "$own/source.sh" "$work" >"$work/build.log" 2>&1 || { echo "the source did not arrive whole"; exit 1; }
    mkdir -p "$work/build"
    cd "$work/build"
    # Nothing of the log is shown: it could have lines of the source.
    ../qemu/configure --target-list=x86_64-softmmu --disable-docs --disable-debug-info --disable-werror >>"$work/build.log" 2>&1 || { echo "configure failed: see build.log, if you may read it"; exit 1; }
    mapfile -t wanted < <(cut -f1 "$own/../../docs/engine-specs/CASES-x86_64.tsv" | grep -v '^#' | sort -u | sed 's#^#tests/qtest/#')
    ninja qemu-img storage-daemon/qemu-storage-daemon "${wanted[@]}" >>"$work/build.log" 2>&1 || { echo "a test was not built: see build.log, if you may read it"; exit 1; }
    rm -rf "$kept"
    mkdir -p "$kept/build/tests/qtest" "$kept/build/storage-daemon"
    cp "${wanted[@]}" "$kept/build/tests/qtest/"
    cp qemu-img "$kept/build/"
    cp storage-daemon/qemu-storage-daemon "$kept/build/storage-daemon/"
    # What they read while they run: the answers that they expect, and the firmware.
    cp -rL tests/data "$kept/build/tests/"
    cp -rL pc-bios "$kept/build/"
    cp ../qemu/tests/dbus-vmstate-daemon.sh "$kept/build/tests/"
    find "$kept/build" -type f -perm -u+x -exec ldd {} + 2>/dev/null | grep -oE '=> /\S+' | cut -c4- | sort -u | while read -r f; do dpkg -S "$f" 2>/dev/null || dpkg -S "/usr$f" 2>/dev/null || true; done | cut -d: -f1 | sort -u >"$kept/needs"
    touch "$kept/whole"
fi
apt-get -qq update
mapfile -t needs <"$kept/needs"
apt-get -qq install -y --no-install-recommends "${needs[@]}" python3 dbus >/dev/null
# As a person and not as root, as some of the tests ask for, and in a copy, so that nothing of one time is left for the next.
useradd -m judge 2>/dev/null || true
[ ! -e /dev/kvm ] || chmod 666 /dev/kvm
place=$(mktemp -d)
cp -r "$kept/build" "$place/"
cp "$program" "$place/build/qemu-system-x86_64"
chmod +x "$place/build/qemu-system-x86_64"
chown -R judge: "$place"
install -m 644 "$own/theirs.py" "$own/../../docs/engine-specs/CASES-x86_64.tsv" "$place/"
cd "$place/build"
exec runuser -u judge -- env HOME=/home/judge python3 -B "$place/theirs.py" "$place/CASES-x86_64.tsv" "$@"
