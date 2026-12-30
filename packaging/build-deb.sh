#!/usr/bin/env bash
# Builds the .deb from the release binaries. Needs a Debian or Ubuntu system with dpkg-dev, no
# older than the oldest one it is meant for: the binaries are tied to its C library.
#
#   cargo build --release --locked && packaging/build-deb.sh [--bin-dir DIR] [--out DIR] [--version V]
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
repo=$(dirname "$here")
bin_dir=$repo/target/release
out=$repo/target/deb
version=

while [ $# -gt 0 ]; do
    case $1 in
        --bin-dir | --out | --version)
            [ $# -ge 2 ] || { echo "$1 needs a value" >&2; exit 2; }
            case $1 in
                --bin-dir) bin_dir=$2 ;;
                --out) out=$2 ;;
                --version) version=$2 ;;
            esac
            shift 2
            ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
done

for tool in dpkg-deb dpkg-shlibdeps dpkg; do
    command -v "$tool" >/dev/null || { echo "$tool is missing: apt install dpkg-dev" >&2; exit 1; }
done
for tool in cargo rustc python3; do
    command -v "$tool" >/dev/null || { echo "$tool is missing: it is needed to gather the licences of the libraries" >&2; exit 1; }
done
if [ -z "$version" ]; then
    version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' "$repo/Cargo.toml")
fi
dpkg --validate-version "$version"

binaries=(oxhive oxhive-vm oxhive-watch oxhive-advice oxhive-cluster oxhive-ha oxhive-balance oxhive-placement oxhive-keeper oxhive-mirror oxhive-net oxhive-front oxhive-node oxhive-devices oxhive-shares oxhive-trace oxhive-update oxhive-volumes oxhive-store oxhive-folders oxhive-box oxhive-backup oxhive-far oxhive-witness)
for b in "${binaries[@]}"; do
    [ -x "$bin_dir/$b" ] || { echo "$bin_dir/$b is missing: run cargo build --release first" >&2; exit 1; }
done

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root=$work/root
doc=$root/usr/share/doc/oxhive
umask 022
install -d "$root/DEBIAN" "$root/usr/bin" "$root/etc/oxhive" "$doc"
for b in "${binaries[@]}"; do
    install -D -m 0755 "$bin_dir/$b" "$root/usr/lib/oxhive/$b"
done
# The supervisor looks for the modules next to its real file.
ln -s ../lib/oxhive/oxhive "$root/usr/bin/oxhive"
for unit in oxhive.service oxhive-acme.service oxhive-acme.socket oxhive-front.service oxhive-keeper.service oxhive-machines.service oxhive-mirror.service oxhive-net.service oxhive-node.service oxhive-seal.service oxhive-devices.socket oxhive-devices.service oxhive-screen.service oxhive-shares.service oxhive-trace.socket oxhive-trace.service oxhive-update.service oxhive-volumes.service oxhive-store.service oxhive-folders.service oxhive-box.service; do
    install -D -m 0644 "$here/systemd/$unit" "$root/usr/lib/systemd/system/$unit"
done
install -m 0755 "$here/screen/oxhive-screen" "$root/usr/lib/oxhive/oxhive-screen"
install -m 0755 "$here/memory/shared-pages" "$root/usr/lib/oxhive/shared-pages"
# Where every version of agetty looks: some read /run/issue.d always, others only without an /etc/issue, so there it could be
# shown twice or never. If the service does not run, the link leads nowhere and nothing is shown.
install -d "$root/etc/issue.d"
ln -s /run/oxhive-screen/issue "$root/etc/issue.d/oxhive.issue"
# The mirror of the system: what puts it together while the node starts, and what is run after a change of the kernel. The scripts
# of this package use the last one.
for to in hooks scripts/local-top scripts/local-block; do
    install -D -m 0755 "$here/mirror/$([ "$to" = hooks ] && echo hook || echo begin)" "$root/usr/share/initramfs-tools/$to/oxhive-mirror"
done
install -m 0755 "$here/mirror/start" "$root/usr/lib/oxhive/mirror-start"
install -m 0755 "$here/mirror/hand-over" "$root/usr/lib/oxhive/mirror-hand-over"
for to in kernel/postinst.d kernel/postrm.d initramfs/post-update.d; do
    install -d "$root/etc/$to"
    ln -s /usr/lib/oxhive/mirror-start "$root/etc/$to/zz-oxhive-mirror"
done
install -m 0644 "$here/etc/oxhive.toml" "$root/etc/oxhive/oxhive.toml"
install -D -m 0644 "$here/etc/needrestart.conf" "$root/etc/needrestart/conf.d/oxhive.conf"
install -m 0644 "$here/README.md" "$doc/README.md"
install -m 0644 "$repo/LICENSE" "$doc/copyright"
# Of the libraries that the programs have inside: whoever gets the package has to get them too.
"$here/licenses.py" text "$(rustc -vV | sed -n 's/^host: //p')" >"$work/notices"
gzip -9n <"$work/notices" >"$doc/third-party-licenses.txt.gz"
install -m 0644 "$repo/crates/oxhive-supervisor/oxhive.example.toml" "$repo/crates/oxhive-watch/watch.example.toml" "$here/etc/volumes.example.toml" "$here/etc/folders.example.toml" "$doc/"
# Not for this node: to be copied to another computer (docs/MEMBERS.md, "The witness").
install -m 0644 "$here/witness/oxhive-witness.service" "$doc/oxhive-witness.service"
for script in postinst prerm postrm; do
    install -m 0755 "$here/deb/$script" "$root/DEBIAN/$script"
done
install -m 0644 "$here/deb/conffiles" "$here/deb/triggers" "$root/DEBIAN/"

# Which C library the binaries need, asked to the tool that knows. It wants a source package.
mkdir "$work/debian"
printf 'Source: oxhive\n\nPackage: oxhive\nArchitecture: any\nDescription: oxhive\n' >"$work/debian/control"
libs=$(cd "$work" && dpkg-shlibdeps -O "${binaries[@]/#/root/usr/lib/oxhive/}" | sed -n 's/^shlibs:Depends=//p')
[ -n "$libs" ] || { echo "could not find out the libraries the binaries need" >&2; exit 1; }

# Not with `du`: what a file takes on the drive is not the same in every computer.
size=$(find "$root" -path "$root/DEBIAN" -prune -o -printf '%y %s\n' | awk '{ n += $1 == "f" ? int(($2 + 1023) / 1024) : 1 } END { print n }')
# The format of everything that Oxhive keeps on a node. It goes up when the version before could not
# read what this one writes, and then an update has no way back. docs/UPDATES.md says more.
data=1
# The newest format of the replicated disks that oxhive-store reads. A node that has them in a newer one does
# not go back to this version; the others are not asked anything.
store=1
# So that the version after it can say which machines are not read by going back to this one.
machines=$("$bin_dir/oxhive-vm" understands)
[ -n "$machines" ] || { echo "oxhive-vm does not say what it understands" >&2; exit 1; }
# A node runs machines of its own processor as they are. Those of the other are translated, and only who wants them needs that part.
arch=$(dpkg --print-architecture)
case $arch in
    amd64) own="qemu-system-x86 (>= 1:8.2)" firmware="ovmf, qemu-system-x86 (>= 1:8.2.2+ds-0ubuntu1.19)" other="qemu-system-arm (>= 1:8.2), qemu-efi-aarch64, qemu-efi-arm" ;;
    arm64) own="qemu-system-arm (>= 1:8.2), ipxe-qemu" firmware="qemu-efi-aarch64" other="qemu-system-x86 (>= 1:8.2), ovmf, qemu-efi-arm" ;;
    *) echo "there is no package for $arch" >&2; exit 1 ;;
esac
cat >"$root/DEBIAN/control" <<EOF
Package: oxhive
Version: $version
Architecture: $arch
Maintainer: Oxhive contributors <oxhive@localhost>
Installed-Size: $size
Depends: $libs, adduser, ca-certificates, init-system-helpers, $own, qemu-utils, tzdata
Recommends: $firmware, smartmontools, e2fsprogs, swtpm, libtss2-esys-3.0.2-0t64, libtss2-mu-4.0.1-0t64, libtss2-rc0t64, libtss2-tcti-device0t64, iproute2, nftables, runc, dmsetup, xz-utils
Suggests: $other, lvm2, thin-provisioning-tools, zfsutils-linux, virtiofsd
Section: admin
Oxhive-Data: $data
Oxhive-Store-Data: $store
Oxhive-Machines: $machines
Priority: optional
Description: Modular manager of QEMU virtual machines
 Creates, runs, backs up and watches virtual machines from a web interface.
 Each module is a process of its own, and the machines keep running while
 Oxhive is restarted or upgraded. Early stage: not for production yet.
EOF
(cd "$root" && find usr -type f -print0 | sort -z | xargs -0 md5sum) >"$root/DEBIAN/md5sums"

mkdir -p "$out"
dpkg-deb --root-owner-group --build "$root" "$out/oxhive_${version}_$arch.deb"
