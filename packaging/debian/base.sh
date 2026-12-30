#!/usr/bin/env bash
# Makes the drive of the node where the trials run: the system that our image installs (packaging/iso/system.sh), with its kernel, of the
# same day, without our package, which is what is tried. On top of it goes only what builds and runs the trials.
# It changes the system where it runs, so it only does it in a container that is thrown away after.
#
#   docker run --rm --privileged -v "$PWD:/src" -w /src debian:13 packaging/debian/base.sh OUT HOME_OF_THE_PROJECT QEMU
#
# QEMU is what packaging/qemu/server/build.sh leaves: the node has ours, as those of the image.
# It leaves node.qcow2, vmlinuz, initrd, packages.tsv and SHA256SUMS in OUT.
set -euo pipefail
own=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
here=$own/../iso
out=$(realpath -m "$1") home=$2 qemu=$(realpath "$3") day=$(cat "$here/day")
[ -e /.dockerenv ] && [ "$(id -u)" = 0 ] && grep -q '^VERSION_CODENAME=trixie$' /etc/os-release || { echo "it only runs as root in a container of Debian 13: see the beginning of this file" >&2; exit 1; }
export LC_ALL=C.UTF-8 TZ=UTC DEBIAN_FRONTEND=noninteractive
umask 022
. "$here/system.sh"
. "$here/../qemu/server/install.sh"
from_day
apt-get -qq install -y --allow-downgrades --no-install-recommends mmdebstrap e2fsprogs python3 qemu-utils >/dev/null
work=$(mktemp -d)
root=$work/root
mkdir -p "$out"
system

# What builds and runs the trials, that no node has. What each trial needs besides, it installs itself.
tools=(sudo git curl gcc libc6-dev make rustup dpkg-dev file xz-utils unzip jq psmisc procps busybox-static cpio)
rm -f "${root:?}/etc/resolv.conf"
cp -L /etc/resolv.conf "$root/etc/resolv.conf"
mount --bind /proc "$root/proc"
chroot "$root" apt-get -qq -o Acquire::Retries=8 update
chroot "$root" apt-get install -qy --no-install-recommends "${tools[@]}" >/dev/null
own_qemu "$qemu"
# Only the medium that installs starts with them, and the installer takes them away too.
chroot "$root" dpkg --purge live-boot live-boot-initramfs-tools >/dev/null
like_a_node "$home"
python3 -B "$here/thin.py" apply "$root"

# As the installer leaves it, with only one drive.
echo "/dev/vda / ext4 errors=remount-ro 0 1" >"$root/etc/fstab"
echo node >"$root/etc/hostname"
printf '127.0.0.1 localhost\n127.0.1.1 node\n::1 localhost ip6-localhost ip6-loopback\n' >"$root/etc/hosts"
printf '[Match]\nName=en*\nType=ether\n\n[Network]\nDHCP=yes\n' >"$root/etc/systemd/network/10-oxhive.network"
chroot "$root" systemctl enable -q systemd-networkd.service systemd-resolved.service systemd-timesyncd.service
# They would take the turn of apt from the trial.
chroot "$root" systemctl mask -q apt-daily.timer apt-daily-upgrade.timer

# The user of the steps is the one that they have in the computer of GitHub, whose folder is shared.
chroot "$root" groupadd -g 1001 runner
chroot "$root" useradd -m -u 1001 -g 1001 -s /bin/bash runner
echo 'runner ALL=(ALL) NOPASSWD:ALL' >"$root/etc/sudoers.d/runner"
chmod 440 "$root/etc/sudoers.d/runner"
install -D -m 0755 "$own/inside.py" "$root/usr/local/lib/trial/inside.py"
install -m 0644 "$own/trial.service" "$root/etc/systemd/system/trial.service"
chroot "$root" systemctl enable -q trial.service

chroot "$root" update-initramfs -u -k all >/dev/null
umount "$root/proc"
gone
chroot "$root" dpkg-query -W -f '${Package}\t${Version}\n' >"$out/packages.tsv"
rm -rf "${root:?}"/var/cache/apt/archives/*.deb "${root:?}"/var/lib/apt/lists/*
ln -sf /run/systemd/resolve/stub-resolv.conf "$root/etc/resolv.conf"
: >"$root/etc/machine-id"
cp "$root"/boot/vmlinuz-* "$out/vmlinuz"
cp "$root"/boot/initrd.img-* "$out/initrd"
truncate -s 80G "$work/disk"
mkfs.ext4 -qF -L node -E lazy_itable_init=1,lazy_journal_init=1 -d "$root" "$work/disk"
qemu-img convert -O qcow2 -c -o compression_type=zstd "$work/disk" "$out/node.qcow2"
(cd "$out" && sha256sum node.qcow2 vmlinuz initrd packages.tsv >SHA256SUMS && cat SHA256SUMS && ls -l)
