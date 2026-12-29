#!/bin/bash
# Makes the optional package oxhive-qemu-arm: the QEMU of the node with the changes of edits.py, for machines and programs for ARM on
# nodes with an Intel or AMD processor. It needs Debian 13 with its sources in apt, and the packages of `apt-get build-dep qemu`.
#
#   packaging/qemu/build-deb.sh OUT [SOURCE]
#
# SOURCE is the folder `source` that server/build.sh left, for the nodes of our image. Without it, it is made from the QEMU of Debian,
# and apt checks the signature of Debian over it. OUT gets the package and, beside it, all its source, which goes wherever the
# package goes: it is GPL-2.0.
set -euo pipefail
[ $# = 1 ] || [ $# = 2 ] || { echo "usage: build-deb.sh OUT [SOURCE]" >&2; exit 2; }
[ "$(dpkg --print-architecture)" = amd64 ] || { echo "only for Intel and AMD" >&2; exit 1; }
here=$(dirname "$(readlink -f "$0")")
mkdir -p "$1"
out=$(readlink -f "$1") from=${2:+$(readlink -f "$2")} work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
chmod 755 "$work"
umask 022
cd "$work"
mkdir source && cd source
if [ -n "$from" ]; then cp "$from"/* .; else apt-get source -q --download-only qemu; fi
dpkg-source -x ./*.dsc ../qemu
version=$(sed -n 's/^Version: //p' ./*.dsc)
case $version in 1:10.0.*) ;; *) echo "the changes are for QEMU 10.0, and this is $version" >&2; exit 1 ;; esac
cd ..
sums=$(cd source && sha256sum ./*)

flags="$(dpkg-buildflags --get CFLAGS) $(dpkg-buildflags --get CPPFLAGS) -ffile-prefix-map=$work/="
configure() {  # folder, options
    local at=$1
    shift
    mkdir "$at"
    (cd "$at" && ../qemu/configure --with-pkgversion="Debian $version, changed by Oxhive" --prefix=/usr --sysconfdir=/etc --localstatedir=/var \
        --firmwarepath=/usr/share/qemu:/usr/lib/ipxe/qemu --disable-install-blobs --disable-download --disable-docs --disable-tools \
        --disable-relocatable --disable-werror --enable-lto --extra-cflags="${flags/-O2/-O3}" "$@" >/dev/null) \
        || { tail -40 "$at/meson-logs/meson-log.txt" >&2; exit 1; }
}
# What Oxhive uses and no more: what is not there cannot fail.
configure machine --without-default-features --target-list=aarch64-softmmu --enable-system --enable-tcg --enable-fdt=system --enable-pixman --enable-png \
    --enable-vnc --enable-slirp --enable-seccomp --enable-cap-ng --enable-attr --enable-linux-aio --enable-linux-io-uring --enable-gnutls --enable-tpm \
    --enable-vhost-user --enable-vhost-kernel --enable-vhost-net --enable-libusb --enable-numa --enable-zstd --enable-membarrier --enable-malloc-trim \
    --enable-keyring --enable-avx2 --enable-avx512bw --enable-coroutine-pool --enable-stack-protector
configure programs --target-list=aarch64-linux-user,arm-linux-user --static --disable-system

root=$work/root at=$work/root/usr/lib/oxhive-qemu doc=$work/root/usr/share/doc/oxhive-qemu-arm
install -d "$root/DEBIAN" "$at" "$doc/changes"
"$here/variants.sh" qemu machine made qemu-system-aarch64=proposal
install -m 755 made/qemu-system-aarch64 "$at/"
for t in qemu-aarch64 qemu-arm; do
    OXHIVE_TARGET=$t "$here/variants.sh" qemu programs made $t=programs
    install -m 755 made/$t "$at/"
done
# Oxhive uses these only while the QEMU of the node beside them is this one: one with a later correction goes before.
echo "$version" >"$at/made-from"
tar -czf "$at/programs.tgz" --owner=0 --group=0 --sort=name -C "$at" made-from qemu-aarch64 qemu-arm
rm "$at/qemu-aarch64" "$at/qemu-arm"
install -m 644 made/patches-qemu-system-aarch64/*.patch "$doc/changes/"
install -m 644 "$here/README.md" "$doc/README.md"
{ printf 'This is QEMU %s of Debian with the changes of the folder `changes`, which are under the licences of the files that they change.\nIts source is oxhive-qemu-arm_%s_source.tar, given out beside this package.\n\n' "$version" "${version#*:}"; cat qemu/debian/copyright; } >"$doc/copyright"
tar -cf "$out/oxhive-qemu-arm_${version#*:}_source.tar" --owner=0 --group=0 --sort=name -C "$work" source -C "$here/.." qemu

mkdir debian
printf 'Source: oxhive-qemu-arm\n\nPackage: oxhive-qemu-arm\nArchitecture: any\nDescription: x\n' >debian/control
libs=$(dpkg-shlibdeps -O "$at/qemu-system-aarch64" | sed -n 's/^shlibs:Depends=//p')
[ -n "$libs" ] || { echo "could not find out the libraries it needs" >&2; exit 1; }
cat >"$root/DEBIAN/control" <<EOF
Package: oxhive-qemu-arm
Version: ${version#*:}+arm1
Architecture: amd64
Maintainer: Oxhive contributors <oxhive@localhost>
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $libs, qemu-system-data, qemu-system-arm, qemu-efi-aarch64
Enhances: oxhive
Section: admin
Priority: optional
Description: Faster QEMU for ARM on Intel and AMD nodes of Oxhive
 The QEMU of the node with changes that make it translate faster. Oxhive uses it
 by itself while it is made from the same version as the qemu-system-arm that is
 installed, and the installed one when it is not.
EOF
(cd "$root" && find usr -type f -print0 | sort -z | xargs -0 md5sum) >"$root/DEBIAN/md5sums"
dpkg-deb --root-owner-group --build "$root" "$out/oxhive-qemu-arm_${version#*:}+arm1_amd64.deb"
echo "$sums"
