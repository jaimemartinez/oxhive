#!/bin/bash
# The tests that are only run when they are asked for, because they need something of the computer:
# a small drive that fills up, a network interface, a real TPM, root, many minutes. And the one that measures what each wall costs, whose figures are said.
#
#     THROWAWAY=1 packaging/trial/asked.sh
#
# As the user that builds, with sudo without a password, QEMU with KVM, swtpm, ovmf, busybox and cpio, and in OXHIVE_KERNEL a kernel with virtio and ext4 inside. The one of a USB device is in devices/node.py.
set -euo pipefail
[ "${THROWAWAY:-}" = 1 ] || { echo "Only for a computer that is thrown away: it makes a drive and an interface"; exit 2; }
: "${OXHIVE_KERNEL:?the path of a kernel}"
w=$(mktemp -d) tap=oxh-asked bad=0
clean() {
    mountpoint -q "$w/at" && sudo umount "$w/at"
    sudo ip link del "$tap" 2>/dev/null || true
    rm -rf "$w"
}
trap clean EXIT
one() { # CRATE KIND TEST: it has to have run, and not only not to have failed.
    echo "== $3"
    cargo test --locked -p "$1" $2 -- --exact --ignored --nocapture "$3" 2>&1 | tee "$w/said" || true
    grep -q "^test result: ok. 1 passed" "$w/said" || { echo "FAILED $3"; bad=1; }
}
small() { # MIB, then as `one`: with an empty drive of that size.
    truncate -s "$1M" "$w/image"; mkfs.ext4 -q -F -m 0 -O ^has_journal "$w/image"; mkdir -p "$w/at"
    sudo mount -o loop "$w/image" "$w/at"; sudo install -d -o "$(id -u)" "$w/at/here"; df -m "$w/at"
    OXHIVE_TEST_SMALL=$w/at/here one "${@:2}"
    # What a program that has just ended had open may take a moment.
    for _ in {1..20}; do sudo umount "$w/at" && break; sleep 0.5; done
    rm "$w/image"
}
cargo build --locked -p oxhive-vm --bins --examples
small 64 oxhive-vm --lib manager::backup::tests::a_restore_that_does_not_fit_says_where_and_leaves_nothing
small 64 oxhive-vm --lib manager::arrive::tests::a_full_drive_makes_it_wait
sudo mount -t tmpfs -o nr_inodes=200,size=50M,uid="$(id -u)" few "$w/at"
OXHIVE_TEST_FEW=$w/at one oxhive-vm --lib manager::backup::tests::a_place_says_how_many_files_fit
sudo umount "$w/at"
sudo mount -t tmpfs -o size=24M,uid="$(id -u)" tight "$w/at"
OXHIVE_TEST_TIGHT=$w/at one oxhive-vm --lib qemu::tests::an_image_without_its_last_tables_is_not_done
sudo umount "$w/at"
small 44 oxhive-backup "--test repo" a_full_drive_loses_nothing
sudo ip tuntap add dev "$tap" mode tap user "$(id -un)"; sudo ip link set "$tap" up
OXHIVE_TEST_NETWORK=tap,ifname=$tap one oxhive-vm --lib confine::tests::network_interfaces_are_handed_over
one oxhive-vm --lib manager::security::tests::a_real_tpm_lives_and_dies_with_its_machine
one oxhive-vm --lib manager::memory::tests::its_tpm_and_its_firmware_are_of_the_same_instant
one oxhive-vm --lib confine::tests::what_it_costs
# As the service starts it, with more priority than usual.
cargo build --locked -p oxhive-supervisor --bins --examples
CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="sudo -n env CI=true" one oxhive-supervisor "--test supervisor" only_what_goes_first_keeps_the_priority
one oxhive-store "--test crash" every_io_point_while_recovering_long
OXHIVE_RUNS=50000 one oxhive-store "--test crash" damage_and_failed_openings_long
OXHIVE_SECONDS=600 one oxhive-store "--test histories" long
# What somebody does with the seed that `long` says when it fails.
OXHIVE_SEED=1 one oxhive-store "--test histories" one_seed
# Three services in a small machine that loses its power, also while it recovers.
one oxhive-store "--test nodes" power::every_node_loses_power_at_once
exit $bad
