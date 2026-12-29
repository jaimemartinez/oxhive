#!/bin/bash
# The tests that only measure. They check little: their figures are to be read, and to be compared with those of the documentation.
#
#     packaging/trial/measures.sh
#
# With QEMU, ovmf and swtpm, in a computer that does nothing else.
set -euo pipefail
w=$(mktemp -d) bad=0
trap 'rm -rf "$w"' EXIT
one() { # CRATE KIND TEST: it has to have run, and not only not to have failed.
    echo "== $3"
    cargo test --release --locked -p "$1" $2 -- --exact --ignored --nocapture "$3" 2>&1 | tee "$w/said" || true
    grep -q "^test result: ok. 1 passed" "$w/said" || { echo "FAILED $3"; bad=1; }
}
lscpu | grep -E 'Model name|^CPU\(s\)'; free -m; df -h /tmp
cargo build --release --locked -p oxhive-vm -p oxhive-backup --bins --examples
one oxhive-backup "--test encrypted" cost
one oxhive-backup "--test repo" speed
one oxhive-far "--test far" what_it_costs
OXHIVE_DIR=$w one oxhive-store "--test crash" speed
one oxhive-store "--test nodes" what_opening_costs
one oxhive-front "--test program" what_it_costs
one oxhive-vm --lib audit::tests::cost
one oxhive-vm --lib screen::encode::tests::how_fast
OXHIVE_TEST_GIB=4 one oxhive-vm --lib manager::arrive::tests::cost
one oxhive-vm --lib manager::migrate::tests::stay::what_a_large_idle_machine_waits_for
one oxhive-vm --lib manager::migrate::tests::stay::how_long_a_move_stays_promised
one oxhive-vm --lib manager::migrate::tests::tpm::what_a_tpm_adds_to_the_pause
one oxhive-vm --lib manager::storage::replicated::tests::served::what_a_copy_costs
exit $bad
