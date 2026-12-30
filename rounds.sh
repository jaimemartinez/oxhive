# One program with the correction and one without, taking turns, four at once.
export TMPDIR=/var/tmp
build() { cargo test --locked -p oxhive-vm --lib --no-run 2>&1 | tee /dev/stderr | sed -n 's/.*unittests.*(\(.*\))/\1/p' | tail -1; }
B=$(realpath "$(build)"); cp "$B" "$B-after"
git apply before.patch; touch crates/oxhive-vm/src/manager/arrive.rs; B2=$(realpath "$(build)"); cp "$B2" "$B-before"
cmp -s "$B-after" "$B-before" && { echo "both are the same"; exit 1; }
cd crates/oxhive-vm
T=manager::arrive::tests
for w in before after; do echo "== the cut on purpose, $w"; for i in 1 2 3 4 5; do "$B-$w" --exact $T::a_cut_while_what_was_behind_is_removed_is_not_for_ever 2>&1 | grep -E "^blockdev-del|^test result"; done; done
one() { for r in $(seq 13); do for w in before after; do
  "$B-$w" --exact $T::a_confined_machine_outlives_what_reads_its_backup > /var/tmp/o-$1-$r-$w 2>&1 && x=ok || x=FAILED
  echo "ROUND $1.$r $w $x $(grep -A1 'panicked at' /var/tmp/o-$1-$r-$w | tail -1 | cut -c1-160)"; done; done; }
for n in 1 2 3 4; do one $n & done; wait
