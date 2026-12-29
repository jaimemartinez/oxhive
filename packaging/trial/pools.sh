#!/bin/bash
# The tests of oxhive-vm with real pools of LVM and ZFS: disks on volumes, moves to other nodes, backups, and a pool that fills up.
#
#     THROWAWAY=1 packaging/trial/pools.sh [TEST]...
#
# As the user that builds, with sudo without a password, QEMU, lvm2, thin-provisioning-tools and zfsutils-linux.
set -euo pipefail
[ "${THROWAWAY:-}" = 1 ] || { echo "Only for a computer that is thrown away: it makes pools of LVM and ZFS"; exit 2; }
w=$(mktemp -d) unit=oxt-volumes bad=0 loops=() all=(
    manager::storage::volumes::tests::a_disk_on_a_volume_is_a_disk
    manager::storage::volumes::tests::an_encrypted_disk_on_a_volume
    manager::storage::volumes::tests::a_new_volume_has_nothing_of_a_deleted_one
    manager::storage::volumes::tests::moves_to_and_from_folders
    manager::storage::volumes::tests::copies_and_clones
    manager::storage::volumes::tests::nothing_is_lost_or_deleted_by_itself
    manager::storage::volumes::tests::goes_with_the_node_without_the_module
    manager::storage::volumes::tests::a_confined_machine_reaches_its_volume_and_no_other
    manager::storage::volumes::tests::one_that_its_drive_damaged_is_checked_and_repaired
    manager::storage::volumes::tests::a_full_pool_pauses_the_machine
    manager::migrate::tests::arrives_on_volumes_and_goes_back
    manager::trial::tests::a_backup_of_a_volume_starts_too
)
clean() {
    sudo systemctl stop $unit 2>/dev/null || true
    for g in oxtvg oxtsmallvg; do sudo vgremove -qff $g >/dev/null 2>&1 || true; done
    for p in oxtpool oxtsmallpool; do sudo zpool destroy -f $p 2>/dev/null || true; done
    for l in "${loops[@]}"; do sudo losetup -d "$l" || true; done
    sudo rm -rf "$w" /etc/oxt-volumes
}
trap clean EXIT
group() { # NAME MIB: a group on a drive of its own, with what a thin pool needs besides its room.
    truncate -s "$(($2 + 100))M" "$w/$1.lvm"
    local l; l=$(sudo losetup -f --show "$w/$1.lvm"); loops+=("$l")
    sudo vgcreate -q "$1vg" "$l"; sudo lvcreate -q --type thin-pool -L "$2M" -n thin "$1vg"
}
pool() { # What the machines write repeats itself: compressed it takes nothing.
    truncate -s "$2M" "$w/$1.zfs"
    sudo zpool create -O compression=off "$1pool" "$w/$1.zfs"; sudo zfs create "$1pool/oxhive"
}
sudo modprobe -a zfs dm_thin_pool
group oxt 6144; pool oxt 6144
group oxtsmall 300; pool oxtsmall 400
sudo lvs; sudo zfs list

cargo build --locked -p oxhive-volumes -p oxhive-vm --bins --examples
sudo install -d -m 755 /etc/oxt-volumes
sudo tee /etc/oxt-volumes/volumes.toml >/dev/null <<END
user = "$(id -un)"
[[pools]]
name = "oxt-lvm"
lvm = "oxtvg/thin"
[[pools]]
name = "oxt-zfs"
zfs = "oxtpool/oxhive"
[[pools]]
name = "oxt-small-lvm"
lvm = "oxtsmallvg/thin"
[[pools]]
name = "oxt-small-zfs"
zfs = "oxtsmallpool/oxhive"
END
sudo install -m 755 "${CARGO_TARGET_DIR:-target}/debug/oxhive-volumes" /etc/oxt-volumes/
volumes=(/etc/oxt-volumes/oxhive-volumes --config /etc/oxt-volumes/volumes.toml --run-dir /run/oxt-volumes)
sudo "${volumes[@]}" check
sudo systemd-run --quiet --unit $unit --property RuntimeDirectory=oxt-volumes "${volumes[@]}" serve
export OXHIVE_TEST_VOLUMES=/run/oxt-volumes/vm.sock
for _ in {1..50}; do [ -S $OXHIVE_TEST_VOLUMES ] && break; sleep 0.2; done

# Each one has to have run, and not only not to have failed.
for t in "${@:-${all[@]}}"; do
    echo "== $t"
    cargo test --locked -p oxhive-vm --lib -- --exact --ignored --nocapture "$t" 2>&1 | tee "$w/said" || true
    grep -q "^test result: ok. 1 passed" "$w/said" || { echo "FAILED $t"; bad=1; sudo lvs -a; sudo zfs list -t all; sudo journalctl --no-pager -n 40 -u $unit; }
done
exit $bad
