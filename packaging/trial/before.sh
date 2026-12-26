#!/bin/bash
# With the programs of a version that was published: its networks and its backups are used by the one of now, and the faults that it
# had with a bad drive are the control of the trial of now.
#
#     THROWAWAY=1 packaging/trial/before.sh [measure]
#
# As the user that builds, with sudo without a password, iproute2, nftables, dmsetup and e2fsprogs. `measure`: only what the copies take.
set -euo pipefail
[ "${THROWAWAY:-}" = 1 ] || { echo "Only for a computer that is thrown away: it makes networks and drives that fail"; exit 2; }
cd "$(dirname "$0")/../.."
# The last one published that did not know of services, and that believed what a copy that failed had left in the drive.
published=afa0905e547206b1e407dd87b138a278f22012a8
w=$(mktemp -d) bad=0 how=() at=debug
[ "${1:-}" != measure ] || { how=(--release); at=release; }
trap 'rm -rf "$w"' EXIT
git cat-file -e "$published^{commit}" 2>/dev/null || git fetch -q --depth 1 origin "$published"
mkdir "$w/tree"
git archive "$published" | tar -x -C "$w/tree"
export CARGO_TARGET_DIR=$PWD/target
now=$CARGO_TARGET_DIR/$at old=$w/target/$at
built() { CARGO_TARGET_DIR=$w/target cargo build --locked "${how[@]}" --manifest-path "$w/tree/Cargo.toml" "$@"; }
built -p oxhive-net -p oxhive-backup --bins
cp "$old/oxhive-net" "$w/net"; cp "$old/oxhive-backup" "$w/old"
# With only the first of its two corrections: it writes again what was left halfway, and gives each piece its name too soon.
python3 - "$w/tree/crates/oxhive-backup/src/repo.rs" <<'X'
import re, sys
text = open(sys.argv[1]).read()
new, n = re.subn(r"        // Far away they arrive whole or not at all\.\n        if self\.listed .*?\n        \}\n", "", text, flags=re.S)
assert n == 1, "what is taken away is not there"
open(sys.argv[1], "w").write(new)
X
built -p oxhive-backup --bins
cp "$old/oxhive-backup" "$w/halfway"
! cmp -s "$w/old" "$w/halfway" || { echo "the two controls are the same program"; exit 1; }
cargo build --locked "${how[@]}" -p oxhive-net -p oxhive-front -p oxhive-backup --bins

one() { # CRATE FILE TEST: it has to have run, and not only not to have failed.
    echo "== $3"
    cargo test --locked -p "$1" --test "$2" -- --exact --ignored --nocapture "$3" 2>&1 | tee "$w/said" || true
    grep -q "^test result: ok. 1 passed" "$w/said" || { echo "FAILED $3"; bad=1; }
}
OXHIVE_SOURCE=$w/source OXHIVE_MIB=200 one oxhive-backup repo make_a_source
if [ $at = release ]; then
    CI=true python3 packaging/trial/backup-drive.py "$w/source" --measure "now=$now/oxhive-backup" "before=$w/old" || bad=1
    exit $bad
fi
chmod 755 "$w"
CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="sudo -n env CI=true OXHIVE_NET_BEFORE=$w/net" one oxhive-net front_before_netns the_version_of_before_has_its_networks_and_the_services_come_back
CI=true python3 packaging/trial/backup-drive.py "$w/source" "$now/oxhive-backup" "$w/halfway" "$w/old" || bad=1
exit $bad
