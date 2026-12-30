#!/usr/bin/env bash
# The kernel of this node and the drivers that a small guest needs, ready for tests/tools/small-guest.sh of oxhive-vm. That of Debian has its
# drives and its network card as modules, and a guest that has only a shell loads them itself, in the order of their names.
#
#   packaging/debian/kernel.sh DIR [MODULE]...
#
# It leaves DIR/vmlinuz and DIR/NN-NAME.ko. With `guest`, instead: packaging/debian/kernel.sh guest OUT.iso [MODULE]... makes the disc.
set -euo pipefail
repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
guest=
[ "$1" != guest ] || { shift; guest=$(realpath -m "$1"); shift; set -- "$(mktemp -d)" "$@"; }
dir=$1; shift
mkdir -p "$dir"
export PATH="$PATH:/usr/sbin:/sbin"
n=10
for m in virtio_pci virtio_blk virtio_scsi virtio_net virtio_balloon virtio_console sd_mod sr_mod ahci ata_piix isofs ext4 "$@"; do
    # A name that does not exist is an error; one that is inside of the kernel gives no file.
    found=$(modprobe --ignore-install --show-depends "$m") || { echo "BROKE: this kernel does not have $m" >&2; exit 2; }
    while read -r kind file _; do
        [ "$kind" = insmod ] || continue
        name=$(basename "$file"); name=${name%%.ko*}
        compgen -G "$dir/??-$name.ko" >/dev/null && continue
        case $file in *.xz) xz -dc "$file" ;; *.zst) zstd -qdc "$file" ;; *) cat "$file" ;; esac >"$dir/$n-$name.ko"
        n=$((n + 1))
    done <<<"$found"
done
cp "/boot/vmlinuz-$(uname -r)" "$dir/vmlinuz"
[ -z "$guest" ] || { bash "$repo/crates/oxhive-vm/tests/tools/small-guest.sh" "$dir/vmlinuz" "$dir"/??-*.ko "$guest"; rm -rf "$dir"; ls -l "$guest"; }
