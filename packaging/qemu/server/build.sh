#!/usr/bin/env bash
# Makes the QEMU of our image: the package of Debian 13 with a later upstream version and our corrections. README.md, in the folder above, says why.
# It changes the system where it runs, so it only does it in a container that is thrown away after.
#
#   docker run --rm -v "$PWD:/src" -w /src debian:13 packaging/qemu/server/build.sh OUT [--test]
#
# OUT, a folder that is empty or not there, gets the packages of a node, `more` with those that only some want, `source` with all the
# source, which goes wherever they go (it is GPL-2.0), and SHA256SUMS. With --test the trials of QEMU for its disks run too, those that
# Debian runs when it builds.
set -euo pipefail
own=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
here=$own/../../iso
out=$(realpath -m "${1:?the folder where they go}") test=${2:-} day=$(cat "$here/day")
[ -e /.dockerenv ] && [ "$(id -u)" = 0 ] && grep -q '^VERSION_CODENAME=trixie$' /etc/os-release || { echo "it only runs as root in a container of Debian 13: see the beginning of this file" >&2; exit 1; }
[ -z "$(ls -A "$out" 2>/dev/null)" ] || { echo "$out is not empty" >&2; exit 1; }
export LC_ALL=C.UTF-8 TZ=UTC DEBIAN_FRONTEND=noninteractive
umask 022

version=$(sed -n '1s/^qemu (\([^)]*\)).*/\1/p' "$own/changelog")
upstream=${version#*:} upstream=${upstream%%+*}
# Who signs what QEMU publishes, as https://www.qemu.org/download/ says. The key itself comes in the source of Debian.
signer=CEACC9E15534EBABB82D3FA03353C9CEF108B584

# The archive of the day of the image, whose signature apt checks.
. "$here/system.sh"
from_day
sed 's/^deb /deb-src /' /tmp/day.list >/etc/apt/sources.list.d/source.list
apt-get -qq update
apt-get -qq install -y --allow-downgrades --no-install-recommends build-essential fakeroot curl devscripts gpg gpgv xz-utils python3 >/dev/null
# Always the same folder, and a new one.
work=/build
mkdir "$work" "$work/debian" "$work/upstream"
cd "$work/debian"
# apt checks the sums of each file against the signed index.
apt-get -qq source --download-only qemu
before=$(sed -n 's/^Version: //p' ./*.dsc)
dpkg-source --skip-patches -x ./*.dsc "$work/theirs" >/dev/null

cd "$work/upstream"
f=qemu-$upstream.tar.xz
for u in "$f" "$f.sig"; do curl -fsSL --retry 5 -o "$u" "https://download.qemu.org/$u"; done
echo "$(cat "$own/upstream.sha256")  $f" | sha256sum --check --strict
gpg --homedir "$(mktemp -d)" --batch --dearmor -o keys.gpg "$work/theirs/debian/upstream/signing-key.asc"
gpgv --keyring "$PWD/keys.gpg" --status-fd 3 "$f.sig" "$f" 3>said
grep -q "^\[GNUPG:\] VALIDSIG $signer " said || { echo "it is not signed by who signs QEMU" >&2; exit 1; }

# Without the programs already made that Debian takes away from it, as Debian does it.
mk-origtargz --package qemu --version "$upstream" --copyright-file "$work/theirs/debian/copyright" --repack --repack-suffix +ds --compression xz --directory "$work" "$f"
cd "$work"
mkdir ours && tar -xJf "qemu_$upstream+ds.orig.tar.xz" --strip-components=1 -C ours
cp -a theirs/debian ours/
# The firmware is in a package that is made with the compilers of eight processors. That of Debian stays, while its source is the same.
for d in pc-bios roms; do
    diff -r "theirs/$d" "ours/$d" >"$d.diff" || { head -20 "$d.diff"; echo "the source of the firmware is another one: qemu-system-data would have to be built too" >&2; exit 1; }
done
python3 -B "$own/debian.py" ours "$before"
(cd ours && make -s -f debian/control.mk debian/control)
apt-get -qq build-dep -y --arch-only --no-install-recommends ./ours >/dev/null
useradd -m builder && chown -R builder: "$work"
options="parallel=$(nproc) noautodbgsym"
[ "$test" = --test ] || options+=" nocheck"
runuser -u builder -- bash -euc '
    dpkg-source -b ours
    cd ours && DEB_BUILD_OPTIONS="$1" dpkg-buildpackage -us -uc -B' _ "$options" >"$work/log" 2>&1 ||
    { grep -nE -B2 -A12 '(error:|Error [0-9]|FAILED|dh_[a-z]*: )' "$work/log" | tail -120; echo ...; tail -40 "$work/log"; exit 1; }
[ "$test" != --test ] || sed -n '/begin testing/,/end testing/p' "$work/log" | tail -200

mkdir -p "$out/more" "$out/source"
file=${version#*:}
for p in qemu-system-x86 qemu-system-common qemu-utils; do cp "${p}_${file}_amd64.deb" "$out/"; done
for p in qemu-system-arm qemu-block-extra; do cp "${p}_${file}_amd64.deb" "$out/more/"; done
# So that apt can take them from that folder.
(cd "$out/more" && dpkg-scanpackages --multiversion . 2>/dev/null >Packages)
cp "qemu_$file.dsc" "qemu_$upstream+ds.orig.tar.xz" "qemu_$file.debian.tar.xz" "$out/source/"
(cd "$out" && find . -type f ! -name SHA256SUMS -printf '%P\n' | LC_ALL=C sort | xargs sha256sum >SHA256SUMS && cat SHA256SUMS && ls -l . more source)
